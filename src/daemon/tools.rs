use std::fmt;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::process::Command;

use crate::config::IntegrationsConfig;
use crate::daemon::safeguards::{self, PrStackSliceSpec};
use crate::daemon::views;
use crate::protocol::{CreateTicketRequest, TicketStatus, UpdateTicketRequest};
use crate::state::{
    AccessLevel, AnalysisPattern, BlockerQuestion, HarnessSafeguards, ProjectBlocker, ProjectPhase,
    ProjectPipelineState, ProjectSpec, SubagentKind, SubagentTemplate, TaskMode,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait SubagentHost: Send + Sync {
    fn spawn_and_run(
        &self,
        name: String,
        kind: SubagentKind,
        task: String,
        role_prompt: String,
        model_id: Option<String>,
        template_id: Option<String>,
    ) -> BoxFuture<'_, Result<String, String>>;

    fn message_subagent(
        &self,
        id_or_name: String,
        message: String,
    ) -> BoxFuture<'_, Result<String, String>>;

    fn list_subagents(&self) -> BoxFuture<'_, Result<String, String>>;

    fn remove_subagent(&self, id_or_name: String) -> BoxFuture<'_, Result<String, String>>;

    fn project_phase_and_spec(&self) -> BoxFuture<'_, (ProjectPhase, Option<ProjectSpec>)>;

    fn project_pipeline(&self) -> BoxFuture<'_, ProjectPipelineState>;

    fn mark_brain_recalled(&self) -> BoxFuture<'_, ()>;

    fn record_ticket_evidence(&self, ticket_id: String, worker_id: String) -> BoxFuture<'_, ()>;

    fn finalize_scope(
        &self,
        spec: ProjectSpec,
        project_name: Option<String>,
        tickets: Vec<CreateTicketRequest>,
        repo_rules_summary: Option<String>,
    ) -> BoxFuture<'_, Result<String, String>>;

    fn start_review(&self, summary: String) -> BoxFuture<'_, Result<String, String>>;

    fn run_cross_model_review(&self, diff_context: String)
    -> BoxFuture<'_, Result<String, String>>;

    fn prepare_pr_stack(
        &self,
        slices: Vec<PrStackSliceSpec>,
    ) -> BoxFuture<'_, Result<String, String>>;

    fn publish_pr_stack(&self) -> BoxFuture<'_, Result<String, String>>;

    fn mark_project_completed(&self, summary: String) -> BoxFuture<'_, Result<String, String>>;

    fn raise_blocker(&self, blocker: ProjectBlocker) -> BoxFuture<'_, Result<String, String>>;

    fn subagent_templates(&self) -> BoxFuture<'_, Vec<SubagentTemplate>>;

    fn mark_analysis_pattern_saved(
        &self,
        _pattern_id: String,
        _pattern_name: String,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

pub const DEFAULT_MAX_LINES: usize = 2000;
pub const DEFAULT_MAX_BYTES: usize = 50 * 1024;
const DEFAULT_BASH_TIMEOUT_SECS: u64 = 120;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: &'static str,
    pub snippet: &'static str,
    pub description: &'static str,
    pub parameters: Value,
}

#[derive(Clone)]
pub struct ToolContext {
    pub cwd: PathBuf,
    pub data_dir: PathBuf,
    pub active_project_id: String,
    pub active_repo_id: String,
    pub integrations: IntegrationsConfig,
    pub access_level: AccessLevel,
    pub task_mode: TaskMode,
    pub selected_pattern: Option<AnalysisPattern>,
    pub role_prompt: Option<String>,
    pub subagent_host: Option<Arc<dyn SubagentHost>>,
}

impl fmt::Debug for ToolContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ToolContext")
            .field("cwd", &self.cwd)
            .field("active_project_id", &self.active_project_id)
            .field("access_level", &self.access_level)
            .field("has_subagent_host", &self.subagent_host.is_some())
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct ToolExecutionResult {
    pub output: String,
    pub is_error: bool,
}

pub fn tool_specs(
    access_level: AccessLevel,
    allow_subagents: bool,
    phase: ProjectPhase,
    task_mode: TaskMode,
) -> Vec<ToolSpec> {
    let mut specs = vec![
        ToolSpec {
            name: "read",
            snippet: "Read file contents",
            description: "Read the contents of a file. Output is truncated to 2000 lines or 50KB (whichever is hit first). Use offset/limit for large files. When you need the full file, continue with offset until complete.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Path to the file to read (relative or absolute)"
                    },
                    "offset": {
                        "type": "integer",
                        "description": "Line number to start reading from (1-indexed)"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of lines to read"
                    }
                },
                "required": ["path"]
            }),
        },
        ToolSpec {
            name: "brain_recall",
            snippet: "Search your configured Brain MCP memories semantically",
            description: "Search memories in the user's configured Brain MCP server for facts, decisions, systems, people, or past context.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Topic or question to search in the Brain MCP"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of matching memories to return (default 8)"
                    }
                },
                "required": ["query"]
            }),
        },
        ToolSpec {
            name: "brain_get_memory",
            snippet: "Read a full memory by UUID from the Brain MCP",
            description: "Retrieve the full text and metadata of a specific memory from the configured Brain MCP by UUID.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Memory UUID returned by brain_recall"
                    }
                },
                "required": ["id"]
            }),
        },
        ToolSpec {
            name: "brain_priorities",
            snippet: "Read your ranked priorities from the Brain MCP",
            description: "Fetch the user's current ranked priorities from the configured Brain MCP.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "include_done": {
                        "type": "boolean",
                        "description": "Include completed priorities (default false)"
                    }
                }
            }),
        },
        ToolSpec {
            name: "tickets_list",
            snippet: "List local Buster tickets",
            description: "List tickets stored locally in Buster (~/.buster/tickets.json), optionally filtered by status (todo, in_progress, done).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "status": {
                        "type": "string",
                        "description": "Optional status filter: todo, in_progress, or done"
                    }
                }
            }),
        },
        ToolSpec {
            name: "github_prs",
            snippet: "List open GitHub PRs (authored or review requested)",
            description: "List open GitHub pull requests using the authenticated gh CLI.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "description": "Which PRs to list: authored, review_requested, or all (default all)"
                    }
                }
            }),
        },
        ToolSpec {
            name: "github_pr_view",
            snippet: "Inspect details, checks, and diff stats for a GitHub PR",
            description: "Fetch metadata, review state, CI status checks, and diff summary for a GitHub pull request.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "number": {
                        "type": "integer",
                        "description": "Pull request number"
                    },
                    "repo": {
                        "type": "string",
                        "description": "Optional owner/name repository slug (defaults to active project repo)"
                    }
                },
                "required": ["number"]
            }),
        },
    ];

    if task_mode == TaskMode::FastAnswer {
        if access_level != AccessLevel::ReadOnly {
            specs.push(bash_tool_spec());
        }
        return specs;
    }

    if task_mode == TaskMode::Analysis {
        specs.push(analysis_patterns_list_tool_spec());
        specs.push(analysis_pattern_save_tool_spec());
        if access_level != AccessLevel::ReadOnly {
            specs.push(bash_tool_spec());
            specs.push(brain_remember_tool_spec());
        }
        if allow_subagents {
            specs.push(ToolSpec {
                name: "subagent_list",
                snippet: "List this task's subagents",
                description: "List all subagents belonging to the active analysis task.",
                parameters: json!({ "type": "object", "properties": {} }),
            });
            if access_level != AccessLevel::ReadOnly {
                specs.push(subagent_spawn_tool_spec());
            }
            specs.push(project_raise_blocker_tool_spec());
        }
        return specs;
    }

    if allow_subagents {
        specs.push(ToolSpec {
            name: "subagent_list",
            snippet: "List this project's permanent and temporary subagents",
            description: "List all subagents belonging to the active project, including their id, name, kind (permanent/temporary), status, and message count.",
            parameters: json!({
                "type": "object",
                "properties": {}
            }),
        });
    }

    if allow_subagents && phase == ProjectPhase::Scoping {
        specs.push(ToolSpec {
            name: "project_finalize_scope",
            snippet: "Install deterministic harness safeguards, verification commands, and local tickets, then switch to autonomous execution",
            description: "Call once the user confirms scope. Installs deterministic harness guardrails (path/command blocks, file/shell toggles, verification gate commands), creates all local tickets in ~/.buster/tickets.json, and immediately unlocks execution tools so you can work freely within the harness constraints.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "project_name": {
                        "type": "string",
                        "description": "Optional concise project title"
                    },
                    "goal": {
                        "type": "string",
                        "description": "Clear statement of the final deliverable"
                    },
                    "requirements": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Concrete requirements"
                    },
                    "allow_file_edits": {
                        "type": "boolean",
                        "description": "Whether edit/write tools are permitted by the harness (default true)"
                    },
                    "allow_shell": {
                        "type": "boolean",
                        "description": "Whether bash is permitted by the harness (default true)"
                    },
                    "blocked_path_patterns": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Paths/prefixes deterministically blocked from edit/write (e.g. infra/, .env)"
                    },
                    "allowed_path_prefixes": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional allowlist of path prefixes where edit/write are permitted"
                    },
                    "blocked_command_patterns": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Shell command substrings deterministically blocked by the harness (e.g. git push, rm -rf)"
                    },
                    "verification_commands": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Shell commands deterministically executed by the harness before project_complete can succeed (e.g. cargo test)"
                    },
                    "tickets": {
                        "type": "array",
                        "description": "Local Buster tickets to create and execute autonomously",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string" },
                                "description": { "type": "string" }
                            },
                            "required": ["title"]
                        }
                    }
                },
                "required": ["goal", "tickets"]
            }),
        });
        specs.push(project_raise_blocker_tool_spec());
        return specs;
    }

    if access_level == AccessLevel::ReadOnly {
        return specs;
    }

    if !allow_subagents {
        specs.extend([
            bash_tool_spec(),
            ToolSpec {
                name: "edit",
                snippet: "Make precise file edits with exact text replacement, including multiple disjoint edits in one call",
                description: "Edit a single file using exact text replacement. Every edits[].oldText must match a unique, non-overlapping region of the original file. If two changes affect the same block or nearby lines, merge them into one edit instead of emitting overlapping edits.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Path to the file to edit (relative or absolute)"
                        },
                        "edits": {
                            "type": "array",
                            "description": "One or more targeted replacements matched against the original file",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "oldText": {
                                        "type": "string",
                                        "description": "Exact text to replace; must uniquely match the original file"
                                    },
                                    "newText": {
                                        "type": "string",
                                        "description": "Replacement text"
                                    }
                                },
                                "required": ["oldText", "newText"]
                            }
                        }
                    },
                    "required": ["path", "edits"]
                }),
            },
            ToolSpec {
                name: "write",
                snippet: "Create or overwrite files",
                description: "Write content to a file. Creates the file if it doesn't exist, overwrites if it does. Automatically creates parent directories.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Path to the file to write (relative or absolute)"
                        },
                        "content": {
                            "type": "string",
                            "description": "Content to write to the file"
                        }
                    },
                    "required": ["path", "content"]
                }),
            },
        ]);
    }

    specs.extend([
        brain_remember_tool_spec(),
        ToolSpec {
            name: "tickets_create",
            snippet: "Create a local Buster ticket",
            description: "Create a new local ticket in Buster (~/.buster/tickets.json).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "Short ticket title"
                    },
                    "description": {
                        "type": "string",
                        "description": "Optional ticket details"
                    },
                    "project_id": {
                        "type": "string",
                        "description": "Optional project ID (defaults to active project)"
                    }
                },
                "required": ["title"]
            }),
        },
        ToolSpec {
            name: "tickets_update",
            snippet: "Update a local Buster ticket's status, title, or description",
            description: "Update a local ticket by identifier (e.g. BUS-1) or UUID.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Ticket identifier (BUS-1) or UUID"
                    },
                    "status": {
                        "type": "string",
                        "description": "New status: todo, in_progress, or done"
                    },
                    "title": {
                        "type": "string",
                        "description": "Updated ticket title"
                    },
                    "description": {
                        "type": "string",
                        "description": "Updated ticket description"
                    }
                },
                "required": ["id"]
            }),
        },
        ToolSpec {
            name: "tickets_delete",
            snippet: "Delete a local Buster ticket",
            description: "Delete a local ticket by identifier (e.g. BUS-1) or UUID.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Ticket identifier (BUS-1) or UUID"
                    }
                },
                "required": ["id"]
            }),
        },
    ]);

    if allow_subagents {
        specs.extend([
            ToolSpec {
                name: "subagent_assign_ticket",
                snippet: "Assign a local ticket (e.g. BUS-2) to a dedicated worker subagent and run it",
                description: "Deterministically marks a local ticket in_progress, spawns a worker subagent with full code/shell access in the project worktree and the ticket context, runs it, and returns its result. Call multiple times in one turn to execute independent tickets in parallel.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "ticket_id": {
                            "type": "string",
                            "description": "Local ticket identifier (e.g. BUS-2) or UUID"
                        },
                        "template": {
                            "type": "string",
                            "description": "Optional configured subagent profile id or name from <available_subagents> (e.g. implementer, scout, reviewer, tester)"
                        },
                        "instructions": {
                            "type": "string",
                            "description": "Additional orchestrator guidance, file pointers, or constraints for this worker"
                        },
                        "kind": {
                            "type": "string",
                            "enum": ["temporary", "permanent"],
                            "description": "temporary (default) for a one-shot ticket worker; permanent to keep it around for follow-ups"
                        },
                        "name": {
                            "type": "string",
                            "description": "Optional subagent label override (defaults to `<ticket_id> · <title>`)"
                        },
                        "role_prompt": {
                            "type": "string",
                            "description": "Optional specialized system instructions for this worker"
                        },
                        "model_id": {
                            "type": "string",
                            "description": "Optional Buster model ID override (e.g. claude-sonnet-4-6, gpt-5-4, gemini-2-5-pro)"
                        }
                    },
                    "required": ["ticket_id"]
                }),
            },
            ToolSpec {
                name: "subagent_spawn",
                snippet: "Spawn a temporary or permanent subagent inside this project and run a task",
                description: "Create a temporary (one-shot) or permanent (stateful, reusable) subagent scoped to this project, run its task immediately, and return its result.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "template": {
                            "type": "string",
                            "description": "Optional configured subagent profile id or name from <available_subagents> (applies its role prompt, default kind, and model)"
                        },
                        "name": {
                            "type": "string",
                            "description": "Short descriptive name for the subagent (e.g. reviewer, scout, test-runner)"
                        },
                        "kind": {
                            "type": "string",
                            "enum": ["temporary", "permanent"],
                            "description": "temporary for a one-shot worker; permanent for a persistent teammate you can message again"
                        },
                        "task": {
                            "type": "string",
                            "description": "The initial task or prompt for the subagent to execute"
                        },
                        "role_prompt": {
                            "type": "string",
                            "description": "Optional specialized system instructions for this subagent"
                        },
                        "model_id": {
                            "type": "string",
                            "description": "Optional Buster model ID override (e.g. claude-sonnet-4-6, claude-opus-4-6, gpt-5-4, gemini-2-5-pro)"
                        }
                    },
                    "required": ["name", "kind", "task"]
                }),
            },
            ToolSpec {
                name: "subagent_message",
                snippet: "Send a follow-up message to an existing project subagent",
                description: "Send a follow-up prompt to an existing subagent in this project by id or name, preserving its prior conversation history.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "Subagent id (e.g. sub-1) or name"
                        },
                        "message": {
                            "type": "string",
                            "description": "Follow-up prompt for the subagent"
                        }
                    },
                    "required": ["id", "message"]
                }),
            },
            ToolSpec {
                name: "subagent_remove",
                snippet: "Remove a temporary or permanent subagent from this project",
                description: "Remove a subagent from the active project by id or name.",
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "Subagent id (e.g. sub-1) or name"
                        }
                    },
                    "required": ["id"]
                }),
            },
        project_raise_blocker_tool_spec(),
        ]);
        match phase {
            ProjectPhase::Executing => {
                specs.push(ToolSpec {
                    name: "project_start_review",
                    snippet: "Verify all tickets and checks pass, then advance to Reviewing",
                    description: "Deterministically verifies all project tickets are done and every verification command passes, then transitions the project into Reviewing for mandatory cross-model audit.",
                    parameters: json!({
                        "type": "object",
                        "properties": {
                            "summary": {
                                "type": "string",
                                "description": "Concise summary of what was built and verified"
                            }
                        },
                        "required": ["summary"]
                    }),
                });
            }
            ProjectPhase::Reviewing => {
                specs.push(ToolSpec {
                    name: "project_run_review",
                    snippet: "Run mandatory cross-model reviewer audit on the full diff and request user sign-off",
                    description: "Deterministically collects the full git diff, repo rules, and spec, runs a cross-model reviewer subagent, and if zero critical findings remain, raises the user sign-off approval popup.",
                    parameters: json!({
                        "type": "object",
                        "properties": {}
                    }),
                });
            }
            ProjectPhase::Stacking => {
                specs.push(ToolSpec {
                    name: "project_prepare_pr_stack",
                    snippet: "Build an ordered stack of verified PR branches and run all tests on every commit",
                    description: "Deterministically creates atomic local branches/commits, runs every verification command on every PR in the stack, and raises the publish confirmation popup before touching GitHub.",
                    parameters: json!({
                        "type": "object",
                        "properties": {
                            "stack": {
                                "type": "array",
                                "description": "Ordered PR slices from base to tip",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "branch_suffix": {
                                            "type": "string",
                                            "description": "Short branch slug (auto-prefixed with configured branch_prefix)"
                                        },
                                        "title": {
                                            "type": "string",
                                            "description": "PR / commit title"
                                        },
                                        "body": {
                                            "type": "string",
                                            "description": "PR description matching the exact diff of this slice"
                                        },
                                        "paths": {
                                            "type": "array",
                                            "items": { "type": "string" },
                                            "description": "File paths included in this PR slice (required when stack has >1 PR)"
                                        }
                                    },
                                    "required": ["branch_suffix", "title", "body"]
                                }
                            }
                        },
                        "required": ["stack"]
                    }),
                });
            }
            ProjectPhase::Publishing => {
                specs.push(ToolSpec {
                    name: "github_publish_stack",
                    snippet: "Push verified stack branches and open linked draft PRs on GitHub (after user approval)",
                    description: "Deterministically pushes each verified stack branch with --force-with-lease and opens linked draft PRs via gh pr create --draft, then marks the project Completed.",
                    parameters: json!({
                        "type": "object",
                        "properties": {}
                    }),
                });
            }
            ProjectPhase::Completed => {
                specs.push(ToolSpec {
                    name: "project_complete",
                    snippet: "Mark this project completed",
                    description: "Record completion summary.",
                    parameters: json!({
                        "type": "object",
                        "properties": {
                            "summary": { "type": "string" }
                        },
                        "required": ["summary"]
                    }),
                });
            }
            ProjectPhase::Scoping => {}
        }
    }

    specs
}

fn bash_tool_spec() -> ToolSpec {
    ToolSpec {
        name: "bash",
        snippet: "Execute bash commands (ls, rg, find, etc.)",
        description: "Execute a bash command in the current working directory. Returns stdout and stderr (tail-truncated to 2000 lines or 50KB). Optionally provide a timeout in seconds.",
        parameters: json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Shell command to execute"
                },
                "timeout": {
                    "type": "integer",
                    "description": "Timeout in seconds (optional)"
                }
            },
            "required": ["command"]
        }),
    }
}

fn brain_remember_tool_spec() -> ToolSpec {
    ToolSpec {
        name: "brain_remember",
        snippet: "Save a durable memory to the Brain MCP",
        description: "Store a new durable fact, preference, or project note in the configured Brain MCP.",
        parameters: json!({
            "type": "object",
            "properties": {
                "title": {
                    "type": "string",
                    "description": "Short memory title"
                },
                "content": {
                    "type": "string",
                    "description": "Memory content"
                },
                "tags": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Tags such as user, feedback, project, reference"
                },
                "source": {
                    "type": "string",
                    "description": "Where this memory came from"
                }
            },
            "required": ["content"]
        }),
    }
}

fn subagent_spawn_tool_spec() -> ToolSpec {
    ToolSpec {
        name: "subagent_spawn",
        snippet: "Spawn a focused subagent to run parallel read-only analysis or investigation",
        description: "Create and immediately run a subagent in the same workspace.",
        parameters: json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Short subagent name"
                },
                "kind": {
                    "type": "string",
                    "enum": ["temporary", "permanent"],
                    "description": "Use temporary for one-off queries or permanent for ongoing specialists"
                },
                "template": {
                    "type": "string",
                    "description": "Optional template id from <available_subagents>"
                },
                "role_prompt": {
                    "type": "string",
                    "description": "Optional specialist instructions"
                },
                "task": {
                    "type": "string",
                    "description": "Focused task for the subagent to run"
                }
            },
            "required": ["name", "kind", "task"]
        }),
    }
}

fn analysis_patterns_list_tool_spec() -> ToolSpec {
    ToolSpec {
        name: "analysis_patterns_list",
        snippet: "Search saved reusable analysis patterns/skills in Buster",
        description: "List or search saved analysis patterns stored in ~/.buster/analysis-patterns.json so you can reuse existing methodology, queries, and caveats instead of starting from scratch.",
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Optional keyword query to filter patterns"
                }
            }
        }),
    }
}

fn analysis_pattern_save_tool_spec() -> ToolSpec {
    ToolSpec {
        name: "analysis_pattern_save",
        snippet: "Save or update a reusable analysis pattern/skill for future runs",
        description: "Persist a repeatable analysis skill/pattern in ~/.buster/analysis-patterns.json (upserts by name or id) so future analysis tasks can reuse the exact steps, queries/commands, and caveats in one click.",
        parameters: json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "Optional existing pattern id to update"
                },
                "name": {
                    "type": "string",
                    "description": "Concise reusable pattern name (e.g. 'Weekly LLM Cost Per Credit')"
                },
                "trigger": {
                    "type": "string",
                    "description": "When to reuse this pattern (1 short sentence)"
                },
                "steps": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Ordered repeatable analysis steps"
                },
                "queries_or_commands": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Reusable SQL queries, CLI commands, or file paths"
                },
                "caveats": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Data gotchas, sanity checks, or known pitfalls"
                }
            },
            "required": ["name", "trigger", "steps"]
        }),
    }
}

fn project_raise_blocker_tool_spec() -> ToolSpec {
    ToolSpec {
        name: "project_raise_blocker",
        snippet: "Show a blocking popup in the UI for questions, decisions, or blockers and mark this project Blocked until resolved",
        description: "Deterministically pauses the run, marks this project Blocked in the sidebar, and displays a compact popup modal. Keep every field ultra-short and scannable—no paragraphs or repetition. Use this for scoping questions, required decisions, or blockers; never ask in plain text.",
        parameters: json!({
            "type": "object",
            "properties": {
                "title": {
                    "type": "string",
                    "description": "Short headline (3-6 words, max 60 chars)"
                },
                "reason": {
                    "type": "string",
                    "description": "One short sentence stating what is blocked (max 140 chars)"
                },
                "action_required": {
                    "type": "string",
                    "description": "One short imperative line for what the user must do (max 140 chars, do not repeat reason)"
                },
                "questions": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "prompt": {
                                "type": "string",
                                "description": "Short one-line question (max 90 chars)"
                            },
                            "options": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Optional 2-3 short suggested answer pills (max 28 chars each)"
                            }
                        },
                        "required": ["prompt"]
                    },
                    "description": "Optional max 3 short questions, each rendered as its own input field with suggested option pills"
                },
                "options": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional max 3 top-level one-click shortcuts (e.g. when no questions, or to accept all defaults; max 32 chars each)"
                },
                "ticket_id": {
                    "type": "string",
                    "description": "Optional blocked ticket identifier (e.g. BUS-9)"
                }
            },
            "required": ["title", "reason", "action_required"]
        }),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_system_prompt(
    cwd: &Path,
    access_level: AccessLevel,
    allow_subagents: bool,
    phase: ProjectPhase,
    spec: Option<&ProjectSpec>,
    role_prompt: Option<&str>,
    subagent_templates: &[SubagentTemplate],
    repo_rules_summary: Option<&str>,
    task_mode: TaskMode,
    selected_pattern: Option<&AnalysisPattern>,
    saved_patterns: &[AnalysisPattern],
) -> String {
    let specs = tool_specs(access_level, allow_subagents, phase, task_mode);
    let tools_list = specs
        .iter()
        .map(|spec| format!("- {}: {}", spec.name, spec.snippet))
        .collect::<Vec<_>>()
        .join("\n");

    if task_mode == TaskMode::FastAnswer {
        let mut sections = vec![
            "You are in FAST ANSWER mode inside Buster. Give the direct, accurate answer as quickly as possible with minimal tool calls. Do not create tickets, do not edit files, do not run verification suites, and do not scope a project.".to_string(),
            format!("<tools>\n{tools_list}\n</tools>"),
            "<rules>\n- Answer the user's literal question directly and concisely.\n- Use `read`, `bash` (read-only lookups), or `brain_recall` only when needed to verify a fact.\n- Never edit files or run destructive/write commands.\n</rules>".to_string(),
        ];
        if let Some(role) = role_prompt.filter(|text| !text.trim().is_empty()) {
            sections.push(format!("<role>\n{}\n</role>", role.trim()));
        }
        sections.push(format!("<cwd>\n{}\n</cwd>", cwd.display()));
        return sections.join("\n\n");
    }

    if task_mode == TaskMode::Analysis {
        let mut sections = vec![
            "You are in ANALYSIS mode inside Buster. Produce a rigorous, evidence-backed analysis (never edit repository code), reuse saved analysis patterns when available, and save the repeatable methodology as a reusable pattern when done.".to_string(),
            format!("<tools>\n{tools_list}\n</tools>"),
            "<rules>\n- Stay strictly analytical: inspect files and run read-only queries/commands; never modify repo code.\n- Check `analysis_patterns_list` and `brain_recall` first so you reuse existing definitions, queries, and caveats.\n- Present exact time windows, metric grains, tables, and concrete numbers.\n- Before finishing, call `analysis_pattern_save` to store or refine the reusable analysis skill/pattern (trigger, steps, exact queries/commands, and caveats) so future runs can reuse it in one click.\n</rules>".to_string(),
        ];
        if let Some(pattern) = selected_pattern {
            let serialized = serde_json::to_string_pretty(pattern).unwrap_or_default();
            sections.push(format!(
                "<selected_analysis_pattern>\nThe user explicitly selected this saved pattern to reuse. Follow its steps, queries/commands, and caveats, and update it via `analysis_pattern_save` if you improve it:\n{serialized}\n</selected_analysis_pattern>"
            ));
        } else if !saved_patterns.is_empty() {
            let summary = saved_patterns
                .iter()
                .take(12)
                .map(|pattern| {
                    format!("- {} (`{}`): {}", pattern.name, pattern.id, pattern.trigger)
                })
                .collect::<Vec<_>>()
                .join("\n");
            sections.push(format!(
                "<available_analysis_patterns>\n{summary}\n</available_analysis_patterns>"
            ));
        }
        if let Some(role) = role_prompt.filter(|text| !text.trim().is_empty()) {
            sections.push(format!("<role>\n{}\n</role>", role.trim()));
        }
        sections.push(format!("<cwd>\n{}\n</cwd>", cwd.display()));
        return sections.join("\n\n");
    }

    let mut rules = Vec::new();
    let can_mutate = access_level != AccessLevel::ReadOnly && phase != ProjectPhase::Scoping;
    let can_run_code_tools = can_mutate && !allow_subagents;
    if can_run_code_tools {
        rules.push("Use bash for file operations like ls, rg, find");
    }
    rules.push("Use read to examine files instead of cat or sed.");
    rules.push("Use brain_recall, brain_get_memory, brain_priorities, and brain_remember to interact directly with the user's Brain MCP.");
    rules.push("Use tickets_list, tickets_create, tickets_update, and tickets_delete to manage Buster's local tickets.");
    rules.push("Use github_prs and github_pr_view to inspect GitHub pull requests.");
    if allow_subagents && can_mutate {
        rules.push("You are the project orchestrator: do not edit files or run shell commands directly. Assign each ticket via subagent_assign_ticket or delegate focused work via subagent_spawn / subagent_message.");
        rules.push("Call multiple subagent_assign_ticket or subagent_spawn tools in a single turn whenever tasks are independent so workers run in parallel.");
        if !subagent_templates.is_empty() {
            rules.push("Choose the best matching subagent profile from <available_subagents> and pass its `template` id when calling subagent_assign_ticket or subagent_spawn.");
        }
        rules.push("Never stop early because of a problem that only blocks a later ticket; complete every unblocked ticket first.");
        rules.push("Before calling project_raise_blocker, ALWAYS check Brain (`brain_recall`) first to see if preferences, IDs, paths, or prior decisions already resolve it. Only call project_raise_blocker if Brain cannot resolve it.");
    }
    if can_run_code_tools {
        rules.push("Use edit for targeted changes. Batch changes to one file in a single call.");
        rules.push("Each edits[].oldText must exactly and uniquely match the original file. Keep matches short and non-overlapping; merge nearby changes without including large unchanged regions.");
        rules.push("Use write only for new files or complete rewrites.");
    } else if access_level == AccessLevel::ReadOnly {
        rules.push("Session is in read-only mode; inspect files without modifying anything.");
    }
    rules.push("Be concise in your responses");
    rules.push("Show file paths clearly when working with files");

    let rules_text = rules
        .into_iter()
        .map(|rule| format!("- {rule}"))
        .collect::<Vec<_>>()
        .join("\n");

    let intro = if allow_subagents {
        "You are the project orchestrator inside Buster, coordinating scoping, local tickets, and dedicated worker subagents in a shared git worktree."
    } else {
        "You are a focused worker subagent inside Buster's shared project worktree. Execute your assigned task cleanly, verify your changes, and return a concise summary of files changed and checks run."
    };
    let mut sections = vec![
        intro.to_string(),
        format!("<tools>\n{tools_list}\n</tools>"),
        format!("<rules>\n{rules_text}\n</rules>"),
    ];

    if allow_subagents {
        match phase {
            ProjectPhase::Scoping => {
                sections.push(
                    "<workflow_phase name=\"scoping\">\n\
                     This project is in SCOPING mode. Do NOT implement changes yet.\n\
                     1. ALWAYS call `brain_recall` on the task topic first (harness blocks `project_finalize_scope` and `project_raise_blocker` until Brain has been checked) and inspect relevant files (`read`) so questions are sharp and grounded.\n\
                     2. To ask scoping questions, confirm safeguards, or flag any blocker that Brain cannot answer, call `project_raise_blocker` (never reply with questions in plain text). Fill `title`, `reason`, `action_required`, concise `questions`, and optional quick-click `options` covering:\n\
                        - Exact goal & acceptance criteria\n\
                        - Concrete local tickets to break the work into\n\
                        - Deterministic harness safeguards (blocked paths, allowed path prefixes, blocked shell commands, read-only vs editable)\n\
                        - Deterministic verification commands the harness should run before allowing completion\n\
                     3. Only ask what isn't already obvious.\n\
                     4. Once confirmed (or if the user asks to skip scoping), call `project_finalize_scope` to install those safeguards & verification commands into the harness, create the local tickets, and immediately dispatch unblocked tickets to subagents.\n\
                     </workflow_phase>"
                        .to_string(),
                );
            }
            ProjectPhase::Executing => {
                sections.push(
                    "<workflow_phase name=\"executing\">\n\
                     Phase 2/6 (Executing): Dispatch every ticket to a configured worker subagent via `subagent_assign_ticket` (pass `template`). Run independent tickets in parallel, review worker outputs, mark verified tickets `done` via `tickets_update` (harness requires subagent evidence per ticket), and call `project_start_review` once all tickets are done. Always check `brain_recall` before calling `project_raise_blocker`.\n\
                     </workflow_phase>"
                        .to_string(),
                );
            }
            ProjectPhase::Reviewing => {
                sections.push(
                    "<workflow_phase name=\"reviewing\">\n\
                     Phase 3/6 (Reviewing): Call `project_run_review` to trigger the mandatory cross-model audit of the full diff against Brain, repo rules, and scoped requirements. If critical findings return, dispatch workers to fix them and re-run `project_run_review`. Once clean, the harness pops up user sign-off automatically.\n\
                     </workflow_phase>"
                        .to_string(),
                );
            }
            ProjectPhase::Stacking => {
                sections.push(
                    "<workflow_phase name=\"stacking\">\n\
                     Phase 4/6 (Stacking): User approved the review. Call `project_prepare_pr_stack` to split the changes into clean ordered PR slices, verify every commit against all tests/rules, and trigger the publish confirmation popup.\n\
                     </workflow_phase>"
                        .to_string(),
                );
            }
            ProjectPhase::Publishing => {
                sections.push(
                    "<workflow_phase name=\"publishing\">\n\
                     Phase 5/6 (Publishing): User approved publishing. Call `github_publish_stack` now to push the verified branches and open linked draft PRs on GitHub.\n\
                     </workflow_phase>"
                        .to_string(),
                );
            }
            ProjectPhase::Completed => {
                sections.push(
                    "<workflow_phase name=\"completed\">\n\
                     This project is completed. Handle follow-up requests concisely.\n\
                     </workflow_phase>"
                        .to_string(),
                );
            }
        }
    }

    if let Some(project_spec) = spec {
        sections.push(format!("<goal>\n{}\n</goal>", project_spec.goal));
    }
    if let Some(rules_summary) = repo_rules_summary
        && !rules_summary.trim().is_empty()
    {
        sections.push(format!("<repo_rules>\n{rules_summary}\n</repo_rules>"));
    }
    if allow_subagents && !subagent_templates.is_empty() {
        let roster = subagent_templates
            .iter()
            .map(|template| {
                let model_note = template
                    .model_id
                    .as_deref()
                    .map(|model| format!(", model: {model}"))
                    .unwrap_or_default();
                format!(
                    "- {} (id: `{}`, default: {}{}): {}",
                    template.name,
                    template.id,
                    template.default_kind.label().to_lowercase(),
                    model_note,
                    template.purpose
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!(
            "<available_subagents>\n{roster}\n</available_subagents>"
        ));
    }

    if let Some(custom_role) = role_prompt.filter(|text| !text.trim().is_empty()) {
        sections.push(format!(
            "<subagent_role>\n{}\n</subagent_role>",
            custom_role.trim()
        ));
    }

    let context_files = load_project_context_files(cwd);
    if !context_files.is_empty() {
        let rendered_context = context_files
            .into_iter()
            .map(|(path, content)| {
                format!(
                    "<project_instructions path=\"{path}\">\n{content}\n</project_instructions>"
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        sections.push(format!(
            "<project_context>\nProject-specific instructions and guidelines:\n\n{rendered_context}\n</project_context>"
        ));
    }

    sections.push(format!("<cwd>\n{}\n</cwd>", cwd.display()));
    sections.join("\n\n")
}

pub fn summarize_tool_call(name: &str, args: &Value) -> String {
    match name {
        "read" | "write" | "edit" => args
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        "bash" => {
            let command = args.get("command").and_then(Value::as_str).unwrap_or("");
            let single_line = command.lines().next().unwrap_or(command).trim();
            truncate_chars(single_line, 80)
        }
        "brain_recall" => args
            .get("query")
            .and_then(Value::as_str)
            .map(|query| truncate_chars(query, 80))
            .unwrap_or_default(),
        "brain_get_memory" => args
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        "brain_priorities" => "active priorities".to_string(),
        "brain_remember" => args
            .get("title")
            .or_else(|| args.get("content"))
            .and_then(Value::as_str)
            .map(|text| truncate_chars(text, 80))
            .unwrap_or_default(),
        "analysis_patterns_list" => args
            .get("query")
            .and_then(Value::as_str)
            .map(|query| truncate_chars(query, 60))
            .unwrap_or_else(|| "all patterns".to_string()),
        "analysis_pattern_save" => args
            .get("name")
            .and_then(Value::as_str)
            .map(|name| format!("save pattern: {}", truncate_chars(name, 60)))
            .unwrap_or_else(|| "save analysis pattern".to_string()),
        "tickets_list" => args
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("all")
            .to_string(),
        "tickets_create" => args
            .get("title")
            .and_then(Value::as_str)
            .map(|title| truncate_chars(title, 80))
            .unwrap_or_default(),
        "tickets_update" | "tickets_delete" => args
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        "github_prs" => args
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or("all")
            .to_string(),
        "github_pr_view" => {
            let number = args.get("number").and_then(Value::as_u64).unwrap_or(0);
            match args.get("repo").and_then(Value::as_str) {
                Some(repo) if !repo.is_empty() => format!("{repo}#{number}"),
                _ => format!("#{number}"),
            }
        }
        "subagent_spawn" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("subagent");
            let kind = args
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("temporary");
            format!("{name} ({kind})")
        }
        "subagent_assign_ticket" => {
            let ticket_id = args
                .get("ticket_id")
                .and_then(Value::as_str)
                .unwrap_or("ticket");
            format!("assign {ticket_id}")
        }
        "subagent_message" | "subagent_remove" => args
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        "subagent_list" => "project subagents".to_string(),
        "project_finalize_scope" => args
            .get("goal")
            .and_then(Value::as_str)
            .map(|goal| truncate_chars(goal, 80))
            .unwrap_or_else(|| "finalize scope".to_string()),
        "project_complete" => "mark project completed".to_string(),
        "project_start_review" => "advance to cross-model review".to_string(),
        "project_run_review" => "cross-model diff & rule review".to_string(),
        "project_prepare_pr_stack" => "build & verify PR stack".to_string(),
        "github_publish_stack" => "push stack & open draft PRs".to_string(),
        "project_raise_blocker" => args
            .get("title")
            .and_then(Value::as_str)
            .map(|title| format!("blocker: {}", truncate_chars(title, 60)))
            .unwrap_or_else(|| "raise blocker".to_string()),
        _ => truncate_chars(&args.to_string(), 80),
    }
}

pub async fn execute_tool(
    name: &str,
    args: &Value,
    phase: ProjectPhase,
    spec: Option<&ProjectSpec>,
    context: &ToolContext,
) -> ToolExecutionResult {
    let read_only_allowed = matches!(
        name,
        "read"
            | "brain_recall"
            | "brain_get_memory"
            | "brain_priorities"
            | "analysis_patterns_list"
            | "tickets_list"
            | "github_prs"
            | "github_pr_view"
            | "subagent_list"
            | "project_finalize_scope"
            | "project_raise_blocker"
    );
    if context.task_mode == TaskMode::Coding && phase == ProjectPhase::Scoping && !read_only_allowed
    {
        return ToolExecutionResult {
            output: format!(
                "Tool `{name}` is locked during Scoping. Finish drilling requirements/safeguards and call `project_finalize_scope` first."
            ),
            is_error: true,
        };
    }
    if matches!(context.task_mode, TaskMode::FastAnswer | TaskMode::Analysis)
        && matches!(name, "edit" | "write")
    {
        return ToolExecutionResult {
            output: format!(
                "Tool `{name}` is disabled in {} mode (read-only on repository code).",
                context.task_mode.label()
            ),
            is_error: true,
        };
    }
    if context.access_level == AccessLevel::ReadOnly && !read_only_allowed {
        return ToolExecutionResult {
            output: format!("Tool `{name}` is blocked in Read only mode."),
            is_error: true,
        };
    }
    if context.task_mode == TaskMode::Coding
        && context.subagent_host.is_some()
        && matches!(name, "bash" | "edit" | "write")
    {
        return ToolExecutionResult {
            output: format!(
                "Main project agent is an orchestrator and cannot call `{name}` directly. Delegate this work to a subagent via `subagent_assign_ticket` or `subagent_spawn`."
            ),
            is_error: true,
        };
    }
    if let Err(blocked_reason) = safeguards::check_tool_safeguards(name, args, spec) {
        return ToolExecutionResult {
            output: blocked_reason,
            is_error: true,
        };
    }

    match name {
        "read" => execute_read(args, &context.cwd),
        "write" => execute_write(args, &context.cwd),
        "edit" => execute_edit(args, &context.cwd),
        "bash" => execute_bash(args, &context.cwd).await,
        "brain_recall" => {
            let result = execute_brain_recall(args, &context.integrations).await;
            if let Some(host) = context.subagent_host.as_ref() {
                host.mark_brain_recalled().await;
            }
            result
        }
        "brain_get_memory" => {
            let result = execute_brain_get_memory(args, &context.integrations).await;
            if let Some(host) = context.subagent_host.as_ref() {
                host.mark_brain_recalled().await;
            }
            result
        }
        "brain_priorities" => {
            let result = execute_brain_priorities(args, &context.integrations).await;
            if let Some(host) = context.subagent_host.as_ref() {
                host.mark_brain_recalled().await;
            }
            result
        }
        "brain_remember" => execute_brain_remember(args, &context.integrations).await,
        "analysis_patterns_list" => execute_analysis_patterns_list(args, &context.data_dir),
        "analysis_pattern_save" => execute_analysis_pattern_save(args, context).await,
        "tickets_list" => execute_tickets_list(args, &context.data_dir),
        "tickets_create" => {
            execute_tickets_create(args, &context.data_dir, &context.active_project_id)
        }
        "tickets_update" => execute_tickets_update(args, phase, context).await,
        "tickets_delete" => execute_tickets_delete(args, &context.data_dir),
        "github_prs" => execute_github_prs(args).await,
        "github_pr_view" => execute_github_pr_view(args, &context.cwd).await,
        "subagent_list" => execute_subagent_list(context).await,
        "subagent_assign_ticket" => execute_subagent_assign_ticket(args, spec, context).await,
        "subagent_spawn" => execute_subagent_spawn(args, context).await,
        "subagent_message" => execute_subagent_message(args, context).await,
        "subagent_remove" => execute_subagent_remove(args, context).await,
        "project_finalize_scope" => execute_finalize_scope(args, context).await,
        "project_start_review" => execute_project_start_review(args, context).await,
        "project_run_review" => execute_project_run_review(context).await,
        "project_prepare_pr_stack" => execute_prepare_pr_stack(args, context).await,
        "github_publish_stack" => execute_publish_pr_stack(context).await,
        "project_complete" => execute_project_complete(args, context).await,
        "project_raise_blocker" => execute_raise_blocker(args, context).await,
        unknown => ToolExecutionResult {
            output: format!("Unknown tool: {unknown}"),
            is_error: true,
        },
    }
}

async fn execute_finalize_scope(args: &Value, context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "project_finalize_scope is only available on the main project agent."
                .to_string(),
            is_error: true,
        };
    };
    let pipeline = host.project_pipeline().await;
    if !pipeline.brain_recalled {
        return ToolExecutionResult {
            output: "Harness scoping gate: call `brain_recall` on this task topic before calling `project_finalize_scope` so requirements and rules align with Brain.".to_string(),
            is_error: true,
        };
    }
    let Some(goal) = args.get("goal").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: goal".to_string(),
            is_error: true,
        };
    };
    let string_list = |key: &str| -> Vec<String> {
        args.get(key)
            .and_then(Value::as_array)
            .map(|array| {
                array
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|text| text.trim().to_string())
                    .filter(|text| !text.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    let allow_file_edits = args
        .get("allow_file_edits")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let allow_shell = args
        .get("allow_shell")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let spec = ProjectSpec {
        goal: goal.trim().to_string(),
        requirements: string_list("requirements"),
        safeguards: HarnessSafeguards {
            allow_file_edits,
            allow_shell,
            blocked_path_patterns: string_list("blocked_path_patterns"),
            allowed_path_prefixes: string_list("allowed_path_prefixes"),
            blocked_command_patterns: string_list("blocked_command_patterns"),
            notes: string_list("safeguards"),
        },
        verification_commands: {
            let primary = string_list("verification_commands");
            if primary.is_empty() {
                string_list("verification")
            } else {
                primary
            }
        },
    };
    let project_name = args
        .get("project_name")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let tickets: Vec<CreateTicketRequest> = args
        .get("tickets")
        .and_then(Value::as_array)
        .map(|array| {
            array
                .iter()
                .filter_map(|item| {
                    let title = item.get("title").and_then(Value::as_str)?.trim();
                    if title.is_empty() {
                        return None;
                    }
                    let description = item
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    Some(CreateTicketRequest {
                        title: title.to_string(),
                        description,
                        project_id: Some(context.active_project_id.clone()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let repo_rules_summary = safeguards::load_repo_rules(&context.cwd);
    match host
        .finalize_scope(spec, project_name, tickets, repo_rules_summary)
        .await
    {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_project_start_review(args: &Value, context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "project_start_review is only available on the project orchestrator."
                .to_string(),
            is_error: true,
        };
    };
    let summary = args
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("Ready for review")
        .to_string();
    match host.start_review(summary).await {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_project_run_review(context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "project_run_review is only available on the project orchestrator.".to_string(),
            is_error: true,
        };
    };
    let diff_context = match safeguards::collect_worktree_diff_for_review(&context.cwd).await {
        Ok(diff) => diff,
        Err(error) => {
            return ToolExecutionResult {
                output: format!("Unable to collect git diff for review: {error}"),
                is_error: true,
            };
        }
    };
    match host.run_cross_model_review(diff_context).await {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_prepare_pr_stack(args: &Value, context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "project_prepare_pr_stack is only available on the project orchestrator."
                .to_string(),
            is_error: true,
        };
    };
    let Some(raw_stack) = args.get("stack").and_then(Value::as_array) else {
        return ToolExecutionResult {
            output: "Missing required parameter: stack".to_string(),
            is_error: true,
        };
    };
    let mut slices = Vec::new();
    for item in raw_stack {
        let Some(branch_suffix) = item
            .get("branch_suffix")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return ToolExecutionResult {
                output: "Each stack item requires a non-empty `branch_suffix`.".to_string(),
                is_error: true,
            };
        };
        let Some(title) = item
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return ToolExecutionResult {
                output: "Each stack item requires a non-empty `title`.".to_string(),
                is_error: true,
            };
        };
        let body = item
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let paths = item
            .get("paths")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();
        slices.push(PrStackSliceSpec {
            branch_suffix: branch_suffix.to_string(),
            title: title.to_string(),
            body,
            paths,
        });
    }
    match host.prepare_pr_stack(slices).await {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_publish_pr_stack(context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "github_publish_stack is only available on the project orchestrator."
                .to_string(),
            is_error: true,
        };
    };
    match host.publish_pr_stack().await {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_project_complete(args: &Value, context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "project_complete is only available on the main project agent.".to_string(),
            is_error: true,
        };
    };
    let summary = args
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("Completed")
        .to_string();
    match host.mark_project_completed(summary).await {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_raise_blocker(args: &Value, context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "project_raise_blocker is only available on the project orchestrator."
                .to_string(),
            is_error: true,
        };
    };
    let pipeline = host.project_pipeline().await;
    if !pipeline.brain_checked_for_blocker {
        return ToolExecutionResult {
            output: "Harness blocker gate: call `brain_recall` about this specific blocker first to try resolving it via Brain before interrupting the user.".to_string(),
            is_error: true,
        };
    }
    let Some(title) = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return ToolExecutionResult {
            output: "Missing required parameter: title".to_string(),
            is_error: true,
        };
    };
    let Some(reason) = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return ToolExecutionResult {
            output: "Missing required parameter: reason".to_string(),
            is_error: true,
        };
    };
    let Some(action_required) = args
        .get("action_required")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return ToolExecutionResult {
            output: "Missing required parameter: action_required".to_string(),
            is_error: true,
        };
    };
    let questions: Vec<BlockerQuestion> = args
        .get("questions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    if let Some(text) = item.as_str() {
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            return None;
                        }
                        return Some(BlockerQuestion {
                            prompt: trimmed.to_string(),
                            options: Vec::new(),
                        });
                    }
                    let prompt = item
                        .get("prompt")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())?;
                    let question_options = item
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|list| {
                            list.iter()
                                .filter_map(Value::as_str)
                                .map(str::trim)
                                .filter(|value| !value.is_empty())
                                .map(ToString::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(BlockerQuestion {
                        prompt: prompt.to_string(),
                        options: question_options,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let options: Vec<String> = args
        .get("options")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    let ticket_id = args
        .get("ticket_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string);

    let mut violations = Vec::new();
    if title.chars().count() > 60 {
        violations.push(format!("title is {} chars (max 60)", title.chars().count()));
    }
    if reason.chars().count() > 140 {
        violations.push(format!(
            "reason is {} chars (max 140; use one short sentence)",
            reason.chars().count()
        ));
    }
    if action_required.chars().count() > 140 {
        violations.push(format!(
            "action_required is {} chars (max 140; one short line, no repetition)",
            action_required.chars().count()
        ));
    }
    if questions.len() > 3 {
        violations.push(format!("{} questions provided (max 3)", questions.len()));
    }
    if let Some(long_q) = questions
        .iter()
        .find(|item| item.prompt.chars().count() > 90)
    {
        violations.push(format!(
            "question is {} chars (max 90 each)",
            long_q.prompt.chars().count()
        ));
    }
    for question in &questions {
        if question.options.len() > 3 {
            violations.push(format!(
                "question has {} options (max 3 per question)",
                question.options.len()
            ));
        }
        if let Some(long_choice) = question
            .options
            .iter()
            .find(|choice| choice.chars().count() > 28)
        {
            violations.push(format!(
                "question option '{}' is {} chars (max 28)",
                truncate_chars(long_choice, 20),
                long_choice.chars().count()
            ));
        }
    }
    if options.len() > 4 {
        violations.push(format!("{} options provided (max 4)", options.len()));
    }
    if let Some(long_opt) = options.iter().find(|item| item.chars().count() > 36) {
        violations.push(format!(
            "option '{}' is {} chars (max 36; 2-5 words)",
            truncate_chars(long_opt, 24),
            long_opt.chars().count()
        ));
    }
    if !violations.is_empty() {
        return ToolExecutionResult {
            output: format!(
                "Blocker rejected for verbosity: {}. Rewrite tightly and call project_raise_blocker again.",
                violations.join("; ")
            ),
            is_error: true,
        };
    }

    let blocker = ProjectBlocker {
        id: uuid::Uuid::new_v4().to_string(),
        title: title.to_string(),
        reason: reason.to_string(),
        action_required: action_required.to_string(),
        questions,
        options,
        ticket_id,
    };
    match host.raise_blocker(blocker).await {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_subagent_list(context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "Subagent management is not available inside a subagent.".to_string(),
            is_error: true,
        };
    };
    match host.list_subagents().await {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_subagent_spawn(args: &Value, context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "Subagent spawning is not available inside a subagent.".to_string(),
            is_error: true,
        };
    };
    let template = match resolve_requested_template(args, host.as_ref()).await {
        Ok(found) => found,
        Err(error) => {
            return ToolExecutionResult {
                output: error,
                is_error: true,
            };
        }
    };
    let Some(name) = args.get("name").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: name".to_string(),
            is_error: true,
        };
    };
    let Some(task) = args.get("task").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: task".to_string(),
            is_error: true,
        };
    };
    let kind = match args.get("kind").and_then(Value::as_str) {
        Some(raw) => match raw.to_lowercase().as_str() {
            "permanent" | "perm" => SubagentKind::Permanent,
            _ => SubagentKind::Temporary,
        },
        None => template
            .as_ref()
            .map(|item| item.default_kind)
            .unwrap_or(SubagentKind::Temporary),
    };
    let custom_role_prompt = args
        .get("role_prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let role_prompt = match (template.as_ref(), custom_role_prompt.is_empty()) {
        (Some(profile), true) => profile.role_prompt.clone(),
        (Some(profile), false) if !profile.role_prompt.trim().is_empty() => {
            format!("{}\n\n{custom_role_prompt}", profile.role_prompt.trim())
        }
        _ => custom_role_prompt.to_string(),
    };
    let model_id = args
        .get("model_id")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| template.as_ref().and_then(|item| item.model_id.clone()));

    match host
        .spawn_and_run(
            name.to_string(),
            kind,
            task.to_string(),
            role_prompt,
            model_id,
            template.map(|item| item.id),
        )
        .await
    {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_subagent_assign_ticket(
    args: &Value,
    spec: Option<&ProjectSpec>,
    context: &ToolContext,
) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "subagent_assign_ticket is only available on the project orchestrator."
                .to_string(),
            is_error: true,
        };
    };
    let Some(raw_ticket_id) = args.get("ticket_id").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: ticket_id".to_string(),
            is_error: true,
        };
    };
    let template = match resolve_requested_template(args, host.as_ref()).await {
        Ok(found) => found,
        Err(error) => {
            return ToolExecutionResult {
                output: error,
                is_error: true,
            };
        }
    };
    let Some(ticket) = views::find_local_ticket(&context.data_dir, raw_ticket_id) else {
        return ToolExecutionResult {
            output: format!("Ticket `{raw_ticket_id}` not found."),
            is_error: true,
        };
    };

    let _ = views::update_local_ticket(
        &context.data_dir,
        &ticket.id,
        UpdateTicketRequest {
            title: None,
            description: None,
            status: Some(TicketStatus::InProgress),
        },
    );

    let kind = match args.get("kind").and_then(Value::as_str) {
        Some(raw) => match raw.to_lowercase().as_str() {
            "permanent" | "perm" => SubagentKind::Permanent,
            _ => SubagentKind::Temporary,
        },
        None => template
            .as_ref()
            .map(|item| item.default_kind)
            .unwrap_or(SubagentKind::Temporary),
    };
    let subagent_name = args
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            format!(
                "{} · {}",
                ticket.identifier,
                truncate_chars(&ticket.title, 36)
            )
        });
    let extra_instructions = args
        .get("instructions")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let custom_role_prompt = args
        .get("role_prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let default_ticket_role = format!(
        "You are the dedicated worker subagent for ticket {} ({}). Complete this ticket end-to-end inside the shared project worktree, run focused checks for your changes, and report files changed, verification output, and any blockers concisely back to the orchestrator.",
        ticket.identifier, ticket.title
    );
    let role_prompt = match (template.as_ref(), custom_role_prompt) {
        (Some(profile), Some(custom)) if !profile.role_prompt.trim().is_empty() => {
            format!("{}\n\n{custom}", profile.role_prompt.trim())
        }
        (Some(profile), None) if !profile.role_prompt.trim().is_empty() => {
            format!("{}\n\n{default_ticket_role}", profile.role_prompt.trim())
        }
        (_, Some(custom)) => custom.to_string(),
        (_, None) => default_ticket_role,
    };
    let model_id = args
        .get("model_id")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .or_else(|| template.as_ref().and_then(|item| item.model_id.clone()));

    let mut task_sections = vec![format!("Ticket: {} — {}", ticket.identifier, ticket.title)];
    if !ticket.description.trim().is_empty() {
        task_sections.push(format!("Description:\n{}", ticket.description.trim()));
    }
    if let Some(project_spec) = spec {
        task_sections.push(format!("Project goal:\n{}", project_spec.goal));
        if !project_spec.requirements.is_empty() {
            let requirements = project_spec
                .requirements
                .iter()
                .map(|item| format!("- {item}"))
                .collect::<Vec<_>>()
                .join("\n");
            task_sections.push(format!("Project requirements:\n{requirements}"));
        }
    }
    if !extra_instructions.is_empty() {
        task_sections.push(format!("Orchestrator instructions:\n{extra_instructions}"));
    }
    let task_prompt = task_sections.join("\n\n");

    match host
        .spawn_and_run(
            subagent_name,
            kind,
            task_prompt,
            role_prompt,
            model_id,
            template.map(|item| item.id),
        )
        .await
    {
        Ok(output) => {
            host.record_ticket_evidence(
                ticket.identifier.clone(),
                output.chars().take(120).collect(),
            )
            .await;
            ToolExecutionResult {
                output: format!(
                    "{{\"ticket\":\"{}\",\"status\":\"in_progress\",\"worker\":{output}}}",
                    ticket.identifier
                ),
                is_error: false,
            }
        }
        Err(error) => ToolExecutionResult {
            output: format!("Worker for {} failed: {error}", ticket.identifier),
            is_error: true,
        },
    }
}

async fn resolve_requested_template(
    args: &Value,
    host: &dyn SubagentHost,
) -> Result<Option<SubagentTemplate>, String> {
    let templates = host.subagent_templates().await;
    let requested = args
        .get("template")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(requested) = requested else {
        if !templates.is_empty() {
            let valid: Vec<&str> = templates.iter().map(|item| item.id.as_str()).collect();
            return Err(format!(
                "Missing required parameter `template`. Pick the best matching subagent profile from Settings: {}",
                valid.join(", ")
            ));
        }
        return Ok(None);
    };
    if let Some(found) = templates.iter().find(|template| {
        template.id.eq_ignore_ascii_case(requested) || template.name.eq_ignore_ascii_case(requested)
    }) {
        return Ok(Some(found.clone()));
    }
    let valid: Vec<&str> = templates.iter().map(|item| item.id.as_str()).collect();
    Err(format!(
        "Unknown subagent template `{requested}`. Configured templates: {}",
        if valid.is_empty() {
            "(none)".to_string()
        } else {
            valid.join(", ")
        }
    ))
}

async fn execute_subagent_message(args: &Value, context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "Subagent messaging is not available inside a subagent.".to_string(),
            is_error: true,
        };
    };
    let Some(id_or_name) = args.get("id").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: id".to_string(),
            is_error: true,
        };
    };
    let Some(message) = args.get("message").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: message".to_string(),
            is_error: true,
        };
    };
    match host
        .message_subagent(id_or_name.to_string(), message.to_string())
        .await
    {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

async fn execute_subagent_remove(args: &Value, context: &ToolContext) -> ToolExecutionResult {
    let Some(host) = context.subagent_host.as_ref() else {
        return ToolExecutionResult {
            output: "Subagent removal is not available inside a subagent.".to_string(),
            is_error: true,
        };
    };
    let Some(id_or_name) = args.get("id").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: id".to_string(),
            is_error: true,
        };
    };
    match host.remove_subagent(id_or_name.to_string()).await {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}
async fn execute_brain_recall(
    args: &Value,
    integrations: &IntegrationsConfig,
) -> ToolExecutionResult {
    let Some(query) = args.get("query").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: query".to_string(),
            is_error: true,
        };
    };
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(8);
    format_json_tool_result(
        views::call_brain_mcp_raw(
            integrations,
            "recall",
            json!({ "query": query, "limit": limit }),
        )
        .await,
    )
}

async fn execute_brain_get_memory(
    args: &Value,
    integrations: &IntegrationsConfig,
) -> ToolExecutionResult {
    let Some(id) = args.get("id").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: id".to_string(),
            is_error: true,
        };
    };
    format_json_tool_result(
        views::call_brain_mcp_raw(integrations, "get_memory", json!({ "id": id })).await,
    )
}

async fn execute_brain_priorities(
    args: &Value,
    integrations: &IntegrationsConfig,
) -> ToolExecutionResult {
    let include_done = args
        .get("include_done")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    format_json_tool_result(
        views::call_brain_mcp_raw(
            integrations,
            "get_priorities",
            json!({ "include_done": include_done }),
        )
        .await,
    )
}

async fn execute_brain_remember(
    args: &Value,
    integrations: &IntegrationsConfig,
) -> ToolExecutionResult {
    let Some(content) = args.get("content").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: content".to_string(),
            is_error: true,
        };
    };
    let mut payload = serde_json::Map::new();
    payload.insert("content".to_string(), json!(content));
    if let Some(title) = args.get("title").and_then(Value::as_str) {
        payload.insert("title".to_string(), json!(title));
    }
    if let Some(tags) = args.get("tags") {
        payload.insert("tags".to_string(), tags.clone());
    }
    if let Some(source) = args.get("source").and_then(Value::as_str) {
        payload.insert("source".to_string(), json!(source));
    }
    format_json_tool_result(
        views::call_brain_mcp_raw(integrations, "remember", Value::Object(payload)).await,
    )
}

fn execute_tickets_list(args: &Value, data_dir: &Path) -> ToolExecutionResult {
    let view = views::load_local_tickets(data_dir);
    let status_filter = args
        .get("status")
        .and_then(Value::as_str)
        .and_then(parse_ticket_status);
    let filtered: Vec<_> = view
        .tickets
        .into_iter()
        .filter(|ticket| status_filter.is_none_or(|expected| ticket.status == expected))
        .collect();
    let serialized = serde_json::to_string_pretty(&filtered).unwrap_or_else(|_| "[]".to_string());
    ToolExecutionResult {
        output: serialized,
        is_error: false,
    }
}

fn execute_tickets_create(
    args: &Value,
    data_dir: &Path,
    active_project_id: &str,
) -> ToolExecutionResult {
    let Some(title) = args.get("title").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: title".to_string(),
            is_error: true,
        };
    };
    let description = args
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let project_id = args
        .get("project_id")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let result = views::create_local_ticket(
        data_dir,
        CreateTicketRequest {
            title: title.to_string(),
            description,
            project_id,
        },
        active_project_id,
    );
    if let Some(error) = result.error {
        return ToolExecutionResult {
            output: error,
            is_error: true,
        };
    }
    let created = result.tickets.first();
    ToolExecutionResult {
        output: serde_json::to_string_pretty(&created).unwrap_or_else(|_| "Created".to_string()),
        is_error: false,
    }
}

async fn execute_tickets_update(
    args: &Value,
    phase: ProjectPhase,
    context: &ToolContext,
) -> ToolExecutionResult {
    let data_dir = &context.data_dir;
    let Some(raw_id) = args.get("id").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: id".to_string(),
            is_error: true,
        };
    };
    let Some(resolved_id) = views::resolve_local_ticket_id(data_dir, raw_id) else {
        return ToolExecutionResult {
            output: format!("Ticket `{raw_id}` not found"),
            is_error: true,
        };
    };
    let status = match args.get("status").and_then(Value::as_str) {
        Some(raw_status) => match parse_ticket_status(raw_status) {
            Some(parsed) => Some(parsed),
            None => {
                return ToolExecutionResult {
                    output: format!(
                        "Invalid status `{raw_status}`; expected todo, in_progress, or done"
                    ),
                    is_error: true,
                };
            }
        },
        None => None,
    };
    if status == Some(TicketStatus::Done)
        && phase == ProjectPhase::Executing
        && let Some(host) = context.subagent_host.as_ref()
        && let Some(ticket) = views::find_local_ticket(data_dir, &resolved_id)
        && ticket.project_id == context.active_project_id
    {
        let pipeline = host.project_pipeline().await;
        if !pipeline.ticket_evidence.contains_key(&ticket.identifier) {
            return ToolExecutionResult {
                output: format!(
                    "Harness ticket-proof gate: cannot mark {} done before a worker subagent has executed it via `subagent_assign_ticket`.",
                    ticket.identifier
                ),
                is_error: true,
            };
        }
    }
    let result = views::update_local_ticket(
        data_dir,
        &resolved_id,
        UpdateTicketRequest {
            title: args
                .get("title")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            description: args
                .get("description")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            status,
        },
    );
    if let Some(error) = result.error {
        return ToolExecutionResult {
            output: error,
            is_error: true,
        };
    }
    let updated = result
        .tickets
        .iter()
        .find(|ticket| ticket.id == resolved_id);
    ToolExecutionResult {
        output: serde_json::to_string_pretty(&updated).unwrap_or_else(|_| "Updated".to_string()),
        is_error: false,
    }
}

fn execute_tickets_delete(args: &Value, data_dir: &Path) -> ToolExecutionResult {
    let Some(raw_id) = args.get("id").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: id".to_string(),
            is_error: true,
        };
    };
    let Some(resolved_id) = views::resolve_local_ticket_id(data_dir, raw_id) else {
        return ToolExecutionResult {
            output: format!("Ticket `{raw_id}` not found"),
            is_error: true,
        };
    };
    let result = views::delete_local_ticket(data_dir, &resolved_id);
    if let Some(error) = result.error {
        return ToolExecutionResult {
            output: error,
            is_error: true,
        };
    }
    ToolExecutionResult {
        output: format!("Deleted ticket {raw_id}"),
        is_error: false,
    }
}

async fn execute_github_prs(args: &Value) -> ToolExecutionResult {
    let scope = args.get("scope").and_then(Value::as_str).unwrap_or("all");
    let data = views::fetch_github_view().await;
    if let Some(error) = data.error
        && data.authored_prs.is_empty()
        && data.review_requested_prs.is_empty()
    {
        return ToolExecutionResult {
            output: error,
            is_error: true,
        };
    }
    let payload = match scope {
        "authored" => json!({ "authored_prs": data.authored_prs }),
        "review_requested" => json!({ "review_requested_prs": data.review_requested_prs }),
        _ => json!({
            "authored_prs": data.authored_prs,
            "review_requested_prs": data.review_requested_prs,
        }),
    };
    ToolExecutionResult {
        output: serde_json::to_string_pretty(&payload).unwrap_or_default(),
        is_error: false,
    }
}

async fn execute_github_pr_view(args: &Value, cwd: &Path) -> ToolExecutionResult {
    let Some(number) = args.get("number").and_then(Value::as_u64) else {
        return ToolExecutionResult {
            output: "Missing required parameter: number".to_string(),
            is_error: true,
        };
    };
    let repo = args.get("repo").and_then(Value::as_str);
    match views::fetch_github_pr_detail(number, repo, cwd).await {
        Ok(output) => ToolExecutionResult {
            output,
            is_error: false,
        },
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

fn parse_ticket_status(raw: &str) -> Option<TicketStatus> {
    match raw.trim().to_lowercase().as_str() {
        "todo" => Some(TicketStatus::Todo),
        "in_progress" | "in progress" => Some(TicketStatus::InProgress),
        "done" => Some(TicketStatus::Done),
        _ => None,
    }
}

fn format_json_tool_result(result: Result<Value, String>) -> ToolExecutionResult {
    match result {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            let (truncated, was_truncated) =
                truncate_tail(&text, DEFAULT_MAX_LINES, DEFAULT_MAX_BYTES);
            ToolExecutionResult {
                output: if was_truncated {
                    format!("[Output truncated to 50KB]\n{truncated}")
                } else {
                    truncated
                },
                is_error: false,
            }
        }
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

fn execute_analysis_patterns_list(args: &Value, data_dir: &Path) -> ToolExecutionResult {
    let query = args.get("query").and_then(Value::as_str);
    let patterns = views::search_analysis_patterns(data_dir, query);
    if patterns.is_empty() {
        return ToolExecutionResult {
            output: "No saved analysis patterns matched.".to_string(),
            is_error: false,
        };
    }
    let serialized = serde_json::to_string_pretty(&patterns).unwrap_or_else(|_| "[]".to_string());
    ToolExecutionResult {
        output: serialized,
        is_error: false,
    }
}

async fn execute_analysis_pattern_save(args: &Value, context: &ToolContext) -> ToolExecutionResult {
    let string_list = |key: &str| -> Vec<String> {
        args.get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let pattern = AnalysisPattern {
        id: args
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        name: args
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        trigger: args
            .get("trigger")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        steps: string_list("steps"),
        queries_or_commands: string_list("queries_or_commands"),
        caveats: string_list("caveats"),
        repo_id: Some(context.active_repo_id.clone()),
        source_project_id: Some(context.active_project_id.clone()),
        updated_at: String::new(),
    };
    match views::save_analysis_pattern(&context.data_dir, pattern) {
        Ok(saved) => {
            if let Some(host) = context.subagent_host.as_ref() {
                host.mark_analysis_pattern_saved(saved.id.clone(), saved.name.clone())
                    .await;
            }
            ToolExecutionResult {
                output: format!(
                    "Saved reusable analysis pattern `{}` ({}). Future Analysis tasks can pick it in one click.",
                    saved.name, saved.id
                ),
                is_error: false,
            }
        }
        Err(error) => ToolExecutionResult {
            output: error,
            is_error: true,
        },
    }
}

fn execute_read(args: &Value, cwd: &Path) -> ToolExecutionResult {
    let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: path".to_string(),
            is_error: true,
        };
    };
    let resolved = resolve_path(raw_path, cwd);
    let bytes = match fs::read(&resolved) {
        Ok(bytes) => bytes,
        Err(error) => {
            return ToolExecutionResult {
                output: format!("Failed to read {}: {error}", resolved.display()),
                is_error: true,
            };
        }
    };
    let content = String::from_utf8_lossy(&bytes);
    let all_lines: Vec<&str> = content.lines().collect();
    let total_lines = all_lines.len();

    let offset = args
        .get("offset")
        .and_then(Value::as_u64)
        .map(|value| value.max(1) as usize)
        .unwrap_or(1);
    let start_index = offset.saturating_sub(1);
    if total_lines > 0 && start_index >= total_lines {
        return ToolExecutionResult {
            output: format!("Offset {offset} is beyond end of file ({total_lines} lines total)"),
            is_error: true,
        };
    }

    let requested_limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .unwrap_or(DEFAULT_MAX_LINES)
        .min(DEFAULT_MAX_LINES);

    let slice = if total_lines == 0 {
        &[][..]
    } else {
        let end_index = (start_index + requested_limit).min(total_lines);
        &all_lines[start_index..end_index]
    };

    let (truncated_text, lines_emitted, hit_byte_limit) =
        truncate_head_lines(slice, DEFAULT_MAX_BYTES);
    let end_line = start_index + lines_emitted;
    let mut output = truncated_text;

    if end_line < total_lines {
        let next_offset = end_line + 1;
        let reason = if hit_byte_limit {
            "50KB limit reached".to_string()
        } else {
            format!("showing lines {offset}-{end_line} of {total_lines}")
        };
        output.push_str(&format!(
            "\n\n[{reason}. Use offset={next_offset} to continue.]"
        ));
    }

    ToolExecutionResult {
        output,
        is_error: false,
    }
}

fn execute_write(args: &Value, cwd: &Path) -> ToolExecutionResult {
    let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: path".to_string(),
            is_error: true,
        };
    };
    let Some(content) = args.get("content").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: content".to_string(),
            is_error: true,
        };
    };
    let resolved = resolve_path(raw_path, cwd);
    if let Some(parent) = resolved.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        return ToolExecutionResult {
            output: format!("Failed creating parent directories for {raw_path}: {error}"),
            is_error: true,
        };
    }
    if let Err(error) = fs::write(&resolved, content) {
        return ToolExecutionResult {
            output: format!("Failed writing {raw_path}: {error}"),
            is_error: true,
        };
    }
    ToolExecutionResult {
        output: format!("Successfully wrote to {raw_path}"),
        is_error: false,
    }
}

#[derive(Deserialize)]
struct EditItem {
    #[serde(rename = "oldText")]
    old_text: String,
    #[serde(rename = "newText")]
    new_text: String,
}

fn execute_edit(args: &Value, cwd: &Path) -> ToolExecutionResult {
    let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: path".to_string(),
            is_error: true,
        };
    };
    let edits = match parse_edit_items(args) {
        Ok(items) if !items.is_empty() => items,
        Ok(_) => {
            return ToolExecutionResult {
                output: "Parameter `edits` must contain at least one edit".to_string(),
                is_error: true,
            };
        }
        Err(message) => {
            return ToolExecutionResult {
                output: message,
                is_error: true,
            };
        }
    };

    let resolved = resolve_path(raw_path, cwd);
    let original = match fs::read_to_string(&resolved) {
        Ok(text) => text,
        Err(error) => {
            return ToolExecutionResult {
                output: format!("Failed reading {raw_path}: {error}"),
                is_error: true,
            };
        }
    };

    let mut matched_ranges: Vec<(usize, usize, String)> = Vec::with_capacity(edits.len());
    for (edit_index, edit) in edits.into_iter().enumerate() {
        if edit.old_text.is_empty() {
            return ToolExecutionResult {
                output: format!("edits[{edit_index}].oldText cannot be empty"),
                is_error: true,
            };
        }
        let occurrences: Vec<(usize, &str)> = original.match_indices(&edit.old_text).collect();
        if occurrences.is_empty() {
            return ToolExecutionResult {
                output: format!(
                    "edits[{edit_index}].oldText not found in {raw_path}. Re-read the file and provide exact text."
                ),
                is_error: true,
            };
        }
        if occurrences.len() > 1 {
            return ToolExecutionResult {
                output: format!(
                    "edits[{edit_index}].oldText matched {} times in {raw_path}; include more surrounding context so it matches uniquely.",
                    occurrences.len()
                ),
                is_error: true,
            };
        }
        let start = occurrences[0].0;
        let end = start + edit.old_text.len();
        matched_ranges.push((start, end, edit.new_text));
    }

    matched_ranges.sort_by_key(|(start, _, _)| *start);
    for pair in matched_ranges.windows(2) {
        if pair[0].1 > pair[1].0 {
            return ToolExecutionResult {
                output: format!(
                    "Overlapping edits in {raw_path}; merge nearby changes into a single edit."
                ),
                is_error: true,
            };
        }
    }

    let mut updated = original;
    let edit_count = matched_ranges.len();
    for (start, end, replacement) in matched_ranges.into_iter().rev() {
        updated.replace_range(start..end, &replacement);
    }

    if let Err(error) = fs::write(&resolved, &updated) {
        return ToolExecutionResult {
            output: format!("Failed writing edited file {raw_path}: {error}"),
            is_error: true,
        };
    }

    ToolExecutionResult {
        output: format!("Successfully applied {edit_count} edit(s) to {raw_path}"),
        is_error: false,
    }
}

fn parse_edit_items(args: &Value) -> Result<Vec<EditItem>, String> {
    if let Some(raw_edits) = args.get("edits") {
        if let Some(json_string) = raw_edits.as_str() {
            return serde_json::from_str::<Vec<EditItem>>(json_string)
                .map_err(|error| format!("Invalid edits JSON string: {error}"));
        }
        if raw_edits.is_object() {
            let single: EditItem = serde_json::from_value(raw_edits.clone())
                .map_err(|error| format!("Invalid edit object: {error}"))?;
            return Ok(vec![single]);
        }
        return serde_json::from_value::<Vec<EditItem>>(raw_edits.clone())
            .map_err(|error| format!("Invalid edits array: {error}"));
    }
    if args.get("oldText").is_some() && args.get("newText").is_some() {
        let single: EditItem = serde_json::from_value(args.clone())
            .map_err(|error| format!("Invalid edit arguments: {error}"))?;
        return Ok(vec![single]);
    }
    Err("Missing required parameter: edits".to_string())
}

async fn execute_bash(args: &Value, cwd: &Path) -> ToolExecutionResult {
    let Some(command_text) = args.get("command").and_then(Value::as_str) else {
        return ToolExecutionResult {
            output: "Missing required parameter: command".to_string(),
            is_error: true,
        };
    };
    if !cwd.exists() {
        return ToolExecutionResult {
            output: format!("Working directory does not exist: {}", cwd.display()),
            is_error: true,
        };
    }
    let timeout_secs = args
        .get("timeout")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_BASH_TIMEOUT_SECS)
        .clamp(1, 600);

    let mut command = Command::new("/bin/zsh");
    command
        .args(["-lc", command_text])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return ToolExecutionResult {
                output: format!("Failed spawning shell command: {error}"),
                is_error: true,
            };
        }
    };

    let output =
        match tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait_with_output())
            .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                return ToolExecutionResult {
                    output: format!("Shell execution failed: {error}"),
                    is_error: true,
                };
            }
            Err(_) => {
                return ToolExecutionResult {
                    output: format!("Command timed out after {timeout_secs}s"),
                    is_error: true,
                };
            }
        };

    let mut combined = String::new();
    if !output.stdout.is_empty() {
        combined.push_str(&String::from_utf8_lossy(&output.stdout));
    }
    if !output.stderr.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&String::from_utf8_lossy(&output.stderr));
    }

    let (truncated, was_truncated) = truncate_tail(&combined, DEFAULT_MAX_LINES, DEFAULT_MAX_BYTES);
    let exit_code = output.status.code().unwrap_or(-1);
    let mut result_text = if truncated.is_empty() {
        format!("(no output; exit code {exit_code})")
    } else if was_truncated {
        format!("[Output tail-truncated to last {DEFAULT_MAX_LINES} lines / 50KB]\n{truncated}")
    } else {
        truncated
    };

    if !output.status.success() {
        if !result_text.ends_with('\n') {
            result_text.push('\n');
        }
        result_text.push_str(&format!("Command exited with code {exit_code}"));
        return ToolExecutionResult {
            output: result_text,
            is_error: true,
        };
    }

    ToolExecutionResult {
        output: result_text,
        is_error: false,
    }
}

pub fn resolve_project_dir(raw_path: &str) -> PathBuf {
    if let Some(suffix) = raw_path.strip_prefix("~/")
        && let Some(home_dir) = dirs::home_dir()
    {
        return home_dir.join(suffix);
    }
    PathBuf::from(raw_path)
}

fn resolve_path(raw_path: &str, cwd: &Path) -> PathBuf {
    let trimmed = raw_path.trim().trim_start_matches('@');
    if let Some(suffix) = trimmed.strip_prefix("~/")
        && let Some(home_dir) = dirs::home_dir()
    {
        return home_dir.join(suffix);
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    }
}

fn load_project_context_files(cwd: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for candidate_name in ["AGENTS.md", "CLAUDE.md"] {
        let candidate_path = cwd.join(candidate_name);
        if candidate_path.is_file()
            && let Ok(content) = fs::read_to_string(&candidate_path)
            && !content.trim().is_empty()
        {
            found.push((
                candidate_path.display().to_string(),
                truncate_chars(content.trim(), 12_000),
            ));
            break;
        }
    }
    found
}

fn truncate_head_lines(lines: &[&str], max_bytes: usize) -> (String, usize, bool) {
    let mut result = String::new();
    let mut count = 0;
    for line in lines {
        let addition = if count == 0 {
            line.len()
        } else {
            line.len() + 1
        };
        if result.len() + addition > max_bytes {
            return (result, count, true);
        }
        if count > 0 {
            result.push('\n');
        }
        result.push_str(line);
        count += 1;
    }
    (result, count, false)
}

fn truncate_tail(content: &str, max_lines: usize, max_bytes: usize) -> (String, bool) {
    let lines: Vec<&str> = content.lines().collect();
    let mut selected_rev = Vec::new();
    let mut bytes_used = 0;
    let mut truncated = false;

    for line in lines.iter().rev() {
        if selected_rev.len() >= max_lines {
            truncated = true;
            break;
        }
        let addition = if selected_rev.is_empty() {
            line.len()
        } else {
            line.len() + 1
        };
        if bytes_used + addition > max_bytes {
            truncated = true;
            break;
        }
        bytes_used += addition;
        selected_rev.push(*line);
    }

    selected_rev.reverse();
    (selected_rev.join("\n"), truncated)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut result: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        result.push_str("...");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_write_edit_and_bash_work_end_to_end() {
        let temp_dir =
            std::env::temp_dir().join(format!("buster-tools-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();
        let full_ctx = ToolContext {
            cwd: temp_dir.clone(),
            data_dir: temp_dir.clone(),
            active_project_id: "buster".to_string(),
            active_repo_id: "buster".to_string(),
            integrations: IntegrationsConfig::default(),
            access_level: AccessLevel::FullAccess,
            task_mode: TaskMode::Coding,
            selected_pattern: None,
            role_prompt: None,
            subagent_host: None,
        };
        let readonly_ctx = ToolContext {
            access_level: AccessLevel::ReadOnly,
            ..full_ctx.clone()
        };

        let write_result = execute_tool(
            "write",
            &json!({ "path": "nested/hello.txt", "content": "alpha\nbeta\ngamma\n" }),
            ProjectPhase::Executing,
            None,
            &full_ctx,
        )
        .await;
        assert!(!write_result.is_error);

        let read_result = execute_tool(
            "read",
            &json!({ "path": "nested/hello.txt", "offset": 2, "limit": 2 }),
            ProjectPhase::Executing,
            None,
            &full_ctx,
        )
        .await;
        assert!(!read_result.is_error);
        assert_eq!(read_result.output, "beta\ngamma");

        let edit_result = execute_tool(
            "edit",
            &json!({
                "path": "nested/hello.txt",
                "edits": [
                    { "oldText": "alpha", "newText": "ALPHA" },
                    { "oldText": "gamma", "newText": "GAMMA" }
                ]
            }),
            ProjectPhase::Executing,
            None,
            &full_ctx,
        )
        .await;
        assert!(!edit_result.is_error);
        assert_eq!(
            fs::read_to_string(temp_dir.join("nested/hello.txt")).unwrap(),
            "ALPHA\nbeta\nGAMMA\n"
        );

        let bash_result = execute_tool(
            "bash",
            &json!({ "command": "cat nested/hello.txt | wc -l" }),
            ProjectPhase::Executing,
            None,
            &full_ctx,
        )
        .await;
        assert!(!bash_result.is_error);
        assert_eq!(bash_result.output.trim(), "3");

        let blocked = execute_tool(
            "bash",
            &json!({ "command": "echo hi" }),
            ProjectPhase::Executing,
            None,
            &readonly_ctx,
        )
        .await;
        assert!(blocked.is_error);

        let scoping_blocked = execute_tool(
            "bash",
            &json!({ "command": "echo hi" }),
            ProjectPhase::Scoping,
            None,
            &full_ctx,
        )
        .await;
        assert!(scoping_blocked.is_error);

        let ticket_created = execute_tool(
            "tickets_create",
            &json!({ "title": "Ship native tools" }),
            ProjectPhase::Executing,
            None,
            &full_ctx,
        )
        .await;
        assert!(!ticket_created.is_error);
        assert!(ticket_created.output.contains("BUS-1"));

        let ticket_updated = execute_tool(
            "tickets_update",
            &json!({ "id": "BUS-1", "status": "in_progress" }),
            ProjectPhase::Executing,
            None,
            &full_ctx,
        )
        .await;
        assert!(!ticket_updated.is_error);
        assert!(ticket_updated.output.contains("in_progress"));

        let ticket_listed = execute_tool(
            "tickets_list",
            &json!({}),
            ProjectPhase::Executing,
            None,
            &readonly_ctx,
        )
        .await;
        assert!(!ticket_listed.is_error);
        assert!(ticket_listed.output.contains("Ship native tools"));

        let blocked_create = execute_tool(
            "tickets_create",
            &json!({ "title": "Blocked" }),
            ProjectPhase::Executing,
            None,
            &readonly_ctx,
        )
        .await;
        assert!(blocked_create.is_error);
    }

    #[test]
    fn system_prompt_reflects_access_level_and_cwd() {
        let temp_dir = PathBuf::from("/tmp/buster-prompt-test");
        let full_prompt = build_system_prompt(
            &temp_dir,
            AccessLevel::FullAccess,
            true,
            ProjectPhase::Executing,
            None,
            None,
            &crate::state::default_subagent_templates(),
            None,
            TaskMode::Coding,
            None,
            &[],
        );
        assert!(full_prompt.contains("- read:"));
        assert!(!full_prompt.contains("- bash:"));
        assert!(!full_prompt.contains("- edit:"));
        assert!(!full_prompt.contains("- write:"));
        assert!(full_prompt.contains("- subagent_assign_ticket:"));
        assert!(full_prompt.contains("- subagent_spawn:"));
        assert!(full_prompt.contains("project orchestrator"));
        assert!(full_prompt.contains("<available_subagents>"));
        assert!(full_prompt.contains("implementer"));
        assert!(full_prompt.contains("<cwd>\n/tmp/buster-prompt-test\n</cwd>"));

        let worker_prompt = build_system_prompt(
            &temp_dir,
            AccessLevel::FullAccess,
            false,
            ProjectPhase::Executing,
            None,
            None,
            &[],
            None,
            TaskMode::Coding,
            None,
            &[],
        );
        assert!(worker_prompt.contains("- bash:"));
        assert!(worker_prompt.contains("- edit:"));
        assert!(worker_prompt.contains("- write:"));
        assert!(!worker_prompt.contains("- subagent_spawn:"));
        assert!(worker_prompt.contains("worker subagent"));

        let scoping_prompt = build_system_prompt(
            &temp_dir,
            AccessLevel::FullAccess,
            true,
            ProjectPhase::Scoping,
            None,
            None,
            &[],
            None,
            TaskMode::Coding,
            None,
            &[],
        );
        assert!(scoping_prompt.contains("- project_finalize_scope:"));
        assert!(scoping_prompt.contains("- project_raise_blocker:"));
        assert!(!scoping_prompt.contains("- bash:"));
        assert!(scoping_prompt.contains("SCOPING mode"));

        let readonly_prompt = build_system_prompt(
            &temp_dir,
            AccessLevel::ReadOnly,
            false,
            ProjectPhase::Executing,
            None,
            Some("Focus on security"),
            &[],
            None,
            TaskMode::Coding,
            None,
            &[],
        );
        assert!(readonly_prompt.contains("- read:"));
        assert!(!readonly_prompt.contains("- bash:"));
        assert!(!readonly_prompt.contains("- subagent_spawn:"));
        assert!(readonly_prompt.contains("Focus on security"));
        assert!(readonly_prompt.contains("read-only mode"));

        let fast_prompt = build_system_prompt(
            &temp_dir,
            AccessLevel::FullAccess,
            true,
            ProjectPhase::Executing,
            None,
            None,
            &[],
            None,
            TaskMode::FastAnswer,
            None,
            &[],
        );
        assert!(fast_prompt.contains("FAST ANSWER mode"));
        assert!(fast_prompt.contains("- bash:"));
        assert!(!fast_prompt.contains("- edit:"));
        assert!(!fast_prompt.contains("- project_finalize_scope:"));

        let analysis_prompt = build_system_prompt(
            &temp_dir,
            AccessLevel::FullAccess,
            true,
            ProjectPhase::Executing,
            None,
            None,
            &[],
            None,
            TaskMode::Analysis,
            None,
            &[],
        );
        assert!(analysis_prompt.contains("ANALYSIS mode"));
        assert!(analysis_prompt.contains("- analysis_pattern_save:"));
        assert!(analysis_prompt.contains("- analysis_patterns_list:"));
        assert!(!analysis_prompt.contains("- edit:"));
    }

    struct MockOrchestratorHost {
        pipeline: tokio::sync::Mutex<ProjectPipelineState>,
    }

    impl SubagentHost for MockOrchestratorHost {
        fn spawn_and_run(
            &self,
            name: String,
            kind: SubagentKind,
            task: String,
            _role_prompt: String,
            _model_id: Option<String>,
            _template_id: Option<String>,
        ) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async move {
                Ok(json!({
                    "subagent_id": "sub-1",
                    "name": name,
                    "kind": kind,
                    "response": format!("completed: {}", truncate_chars(&task, 40)),
                })
                .to_string())
            })
        }

        fn message_subagent(
            &self,
            _id_or_name: String,
            _message: String,
        ) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("ok".to_string()) })
        }

        fn list_subagents(&self) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("[]".to_string()) })
        }

        fn remove_subagent(&self, _id_or_name: String) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("removed".to_string()) })
        }

        fn project_phase_and_spec(&self) -> BoxFuture<'_, (ProjectPhase, Option<ProjectSpec>)> {
            Box::pin(async { (ProjectPhase::Executing, None) })
        }

        fn project_pipeline(&self) -> BoxFuture<'_, ProjectPipelineState> {
            Box::pin(async { self.pipeline.lock().await.clone() })
        }

        fn mark_brain_recalled(&self) -> BoxFuture<'_, ()> {
            Box::pin(async {
                let mut guard = self.pipeline.lock().await;
                guard.brain_recalled = true;
                guard.brain_checked_for_blocker = true;
            })
        }

        fn record_ticket_evidence(
            &self,
            ticket_id: String,
            worker_id: String,
        ) -> BoxFuture<'_, ()> {
            Box::pin(async move {
                self.pipeline
                    .lock()
                    .await
                    .ticket_evidence
                    .insert(ticket_id, worker_id);
            })
        }

        fn finalize_scope(
            &self,
            _spec: ProjectSpec,
            _project_name: Option<String>,
            _tickets: Vec<CreateTicketRequest>,
            _repo_rules_summary: Option<String>,
        ) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("finalized".to_string()) })
        }

        fn start_review(&self, _summary: String) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("reviewing".to_string()) })
        }

        fn run_cross_model_review(
            &self,
            _diff_context: String,
        ) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("reviewed".to_string()) })
        }

        fn prepare_pr_stack(
            &self,
            _slices: Vec<PrStackSliceSpec>,
        ) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("stacked".to_string()) })
        }

        fn publish_pr_stack(&self) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("published".to_string()) })
        }

        fn mark_project_completed(
            &self,
            _summary: String,
        ) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { Ok("completed".to_string()) })
        }

        fn raise_blocker(&self, blocker: ProjectBlocker) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async move {
                self.pipeline.lock().await.brain_checked_for_blocker = false;
                Ok(format!("blocker raised: {}", blocker.title))
            })
        }

        fn subagent_templates(&self) -> BoxFuture<'_, Vec<SubagentTemplate>> {
            Box::pin(async { crate::state::default_subagent_templates() })
        }
    }

    #[tokio::test]
    async fn orchestrator_blocks_direct_code_tools_and_assigns_tickets_to_subagents() {
        let temp_dir =
            std::env::temp_dir().join(format!("buster-orchestrator-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();
        let mock_host = Arc::new(MockOrchestratorHost {
            pipeline: tokio::sync::Mutex::new(ProjectPipelineState::default()),
        });
        let orchestrator_ctx = ToolContext {
            cwd: temp_dir.clone(),
            data_dir: temp_dir.clone(),
            active_project_id: "project-1".to_string(),
            active_repo_id: "buster".to_string(),
            integrations: IntegrationsConfig::default(),
            access_level: AccessLevel::FullAccess,
            task_mode: TaskMode::Coding,
            selected_pattern: None,
            role_prompt: None,
            subagent_host: Some(mock_host.clone()),
        };

        let blocked_bash = execute_tool(
            "bash",
            &json!({ "command": "echo hi" }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(blocked_bash.is_error);
        assert!(blocked_bash.output.contains("orchestrator"));

        let blocked_write = execute_tool(
            "write",
            &json!({ "path": "a.txt", "content": "hi" }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(blocked_write.is_error);

        let created = execute_tool(
            "tickets_create",
            &json!({ "title": "Implement stop endpoint", "description": "Add cancel route" }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(!created.is_error);

        let premature_done = execute_tool(
            "tickets_update",
            &json!({ "id": "BUS-1", "status": "done" }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(premature_done.is_error);
        assert!(premature_done.output.contains("ticket-proof gate"));

        let missing_template = execute_tool(
            "subagent_assign_ticket",
            &json!({ "ticket_id": "BUS-1" }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(missing_template.is_error);
        assert!(missing_template.output.contains("template"));

        let assigned = execute_tool(
            "subagent_assign_ticket",
            &json!({
                "ticket_id": "BUS-1",
                "template": "implementer",
                "instructions": "Include unit tests"
            }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(!assigned.is_error);
        assert!(assigned.output.contains("BUS-1"));
        assert!(assigned.output.contains("sub-1"));

        let ticket = views::find_local_ticket(&temp_dir, "BUS-1").unwrap();
        assert_eq!(ticket.status, TicketStatus::InProgress);

        let done_after_worker = execute_tool(
            "tickets_update",
            &json!({ "id": "BUS-1", "status": "done" }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(!done_after_worker.is_error);

        let blocker_before_brain = execute_tool(
            "project_raise_blocker",
            &json!({
                "title": "Xcode required",
                "reason": "Only Command Line Tools are installed",
                "action_required": "Install Xcode from the App Store"
            }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(blocker_before_brain.is_error);
        assert!(blocker_before_brain.output.contains("brain_recall"));

        mock_host.mark_brain_recalled().await;

        let blocker_result = execute_tool(
            "project_raise_blocker",
            &json!({
                "title": "Xcode required",
                "reason": "Only Command Line Tools are installed",
                "action_required": "Install Xcode from the App Store",
                "options": ["Installed Xcode", "Skip simulator tests"],
                "ticket_id": "BUS-9"
            }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(!blocker_result.is_error);
        assert!(blocker_result.output.contains("Xcode required"));

        let second_blocker_without_fresh_brain = execute_tool(
            "project_raise_blocker",
            &json!({
                "title": "Another blocker",
                "reason": "Missing team ID",
                "action_required": "Provide team ID"
            }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(second_blocker_without_fresh_brain.is_error);
        assert!(
            second_blocker_without_fresh_brain
                .output
                .contains("brain_recall")
        );

        mock_host.mark_brain_recalled().await;

        let verbose_blocker = execute_tool(
            "project_raise_blocker",
            &json!({
                "title": "Xcode required",
                "reason": "a".repeat(200),
                "action_required": "Install Xcode"
            }),
            ProjectPhase::Executing,
            None,
            &orchestrator_ctx,
        )
        .await;
        assert!(verbose_blocker.is_error);
        assert!(verbose_blocker.output.contains("verbosity"));

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
