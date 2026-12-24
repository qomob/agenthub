//! Declarative adapters for agents whose layout is documented upstream.
//!
//! These adapters keep the data-only parts of an adapter in one `AgentSpec`
//! table so adding an agent stays reviewable and cheap. Every path below has
//! an upstream or peer-manifest source recorded in the adapter notes; no real
//! host has verified them yet, so `detect()` returns
//! `AgentStatus::VerificationRequired` and `support_level()` never claims L4.
//! Once a real-host test produces evidence, flip `verified` and record it in
//! `docs/AGENT-COMPATIBILITY.md` / `docs/ADAPTER-SPEC.md`.

use std::path::{Path, PathBuf};

use super::{find_app, AgentAdapter, Detection, McpTargetSpec};
use crate::model::{
    AgentStatus, McpTransport, PluginSupport, Scope, SupportLevel, SymlinkSupport,
};

pub struct McpTargetDef {
    pub path: &'static str,
    pub format: &'static str,
    pub transports: &'static [McpTransport],
    pub notes: &'static [&'static str],
}

pub struct AgentSpec {
    pub id: &'static str,
    pub key: &'static str,
    pub name: &'static str,
    pub vendor: &'static str,
    pub official_url: Option<&'static str>,
    /// Paths relative to home that signal an install. The first existing one
    /// is reported as `home_path`.
    pub detect_dirs: &'static [&'static str],
    /// App bundle names searched in `/Applications` and `<home>/Applications`.
    pub app_names: &'static [&'static str],
    pub symlink_support: SymlinkSupport,
    pub plugin_support: PluginSupport,
    pub restart_note: Option<&'static str>,
    /// Global skill roots (scan only or scan + install).
    pub skill_roots: &'static [&'static str],
    /// Writable install roots; must be a subset of `skill_roots`.
    pub install_roots: &'static [&'static str],
    pub project_skill_roots: &'static [&'static str],
    pub mcp_targets: &'static [McpTargetDef],
    /// Agents that resolve a config file by "first existing". When non-empty
    /// the first existing candidate wins, otherwise the first candidate is
    /// used for the first `mcp_targets` entry.
    pub mcp_path_candidates: &'static [&'static str],
    pub project_mcp_targets: &'static [McpTargetDef],
    pub notes: &'static [&'static str],
    /// True only once a real-host test has produced evidence.
    pub verified: bool,
}

struct SpecAdapter(&'static AgentSpec);

impl SpecAdapter {
    fn project_targets(&self, specs: &'static [McpTargetDef], project: &Path) -> Vec<McpTargetSpec> {
        specs
            .iter()
            .map(|def| McpTargetSpec {
                path: project.join(def.path),
                format: def.format,
                scope: Scope::Project,
                transports: def.transports.to_vec(),
                notes: def.notes.iter().map(|note| note.to_string()).collect(),
            })
            .collect()
    }
}

impl AgentAdapter for SpecAdapter {
    fn id(&self) -> &'static str {
        self.0.id
    }

    fn key(&self) -> &'static str {
        self.0.key
    }

    fn name(&self) -> &'static str {
        self.0.name
    }

    fn vendor(&self) -> &'static str {
        self.0.vendor
    }

    fn symlink_support(&self) -> SymlinkSupport {
        self.0.symlink_support
    }

    fn plugin_support(&self) -> PluginSupport {
        self.0.plugin_support
    }

    fn official_url(&self) -> Option<&'static str> {
        self.0.official_url
    }

    fn requires_restart_note(&self) -> Option<&'static str> {
        self.0.restart_note
    }

    fn support_level(&self) -> SupportLevel {
        if self.0.verified && !self.0.install_roots.is_empty() {
            return SupportLevel::L4;
        }
        if !self.0.mcp_targets.is_empty() || !self.0.project_mcp_targets.is_empty() {
            return SupportLevel::L3;
        }
        if !self.0.install_roots.is_empty() {
            return SupportLevel::L2;
        }
        if !self.0.skill_roots.is_empty() {
            return SupportLevel::L1;
        }
        SupportLevel::L0
    }

    fn detect(&self, home: &Path) -> Detection {
        let mut evidence = Vec::new();
        let mut detected_home = None;
        for rel in self.0.detect_dirs {
            let path = home.join(rel);
            if path.exists() {
                if detected_home.is_none() {
                    detected_home = Some(path.clone());
                }
                evidence.push(path.to_string_lossy().to_string());
            }
        }
        let app = if self.0.app_names.is_empty() {
            None
        } else {
            find_app(home, self.0.app_names)
        };
        if let Some(app) = &app {
            evidence.push(app.to_string_lossy().to_string());
        }
        if evidence.is_empty() {
            return Detection::not_installed(vec![format!(
                "{} was not found on this Mac.",
                self.0.name
            )]);
        }
        let mut notes: Vec<String> = self.0.notes.iter().map(|note| note.to_string()).collect();
        if !self.0.verified {
            notes.push(
                "Adapter paths are declared from upstream documentation and peer manifests; real-host verification is pending."
                    .to_string(),
            );
        }
        Detection {
            status: if self.0.verified {
                AgentStatus::Installed
            } else {
                AgentStatus::VerificationRequired
            },
            app_path: app,
            home_path: detected_home,
            evidence,
            notes,
        }
    }

    fn skill_roots(&self, home: &Path) -> Vec<PathBuf> {
        self.0.skill_roots.iter().map(|rel| home.join(rel)).collect()
    }

    fn install_roots(&self, home: &Path) -> Vec<PathBuf> {
        self.0.install_roots.iter().map(|rel| home.join(rel)).collect()
    }

    fn mcp_target_specs(&self, home: &Path) -> Vec<McpTargetSpec> {
        let mut out = Vec::new();
        for (index, def) in self.0.mcp_targets.iter().enumerate() {
            // Agents with "first existing" precedence (OpenCode, CodeBuddy)
            // resolve against the user's real files; when none exist yet the
            // natural default is the definition path itself.
            let path = if index == 0 && !self.0.mcp_path_candidates.is_empty() {
                self.0
                    .mcp_path_candidates
                    .iter()
                    .map(|rel| home.join(rel))
                    .find(|candidate| candidate.is_file())
                    .unwrap_or_else(|| home.join(def.path))
            } else {
                home.join(def.path)
            };
            out.push(McpTargetSpec {
                path,
                format: def.format,
                scope: Scope::Global,
                transports: def.transports.to_vec(),
                notes: def.notes.iter().map(|note| note.to_string()).collect(),
            });
        }
        out
    }

    fn project_skill_roots(&self, project: &Path) -> Vec<PathBuf> {
        self.0
            .project_skill_roots
            .iter()
            .map(|rel| project.join(rel))
            .collect()
    }

    fn project_mcp_target_specs(&self, project: &Path) -> Vec<McpTargetSpec> {
        self.project_targets(self.0.project_mcp_targets, project)
    }
}

const JSON_STDIO_HTTP_SSE: &[McpTransport] = &[
    McpTransport::Stdio,
    McpTransport::Http,
    McpTransport::Sse,
];
const JSON_STDIO_HTTP_STREAMABLE: &[McpTransport] = &[
    McpTransport::Stdio,
    McpTransport::Http,
    McpTransport::StreamableHttp,
];
const JSON_ALL: &[McpTransport] = &[
    McpTransport::Stdio,
    McpTransport::Http,
    McpTransport::Sse,
    McpTransport::StreamableHttp,
];
const TOML_STDIO_SSE: &[McpTransport] = &[McpTransport::Stdio, McpTransport::Sse];

const fn json_mcp_def(
    path: &'static str,
    transports: &'static [McpTransport],
    notes: &'static [&'static str],
) -> McpTargetDef {
    McpTargetDef {
        path,
        format: "json:mcpServers",
        transports,
        notes,
    }
}

const fn json_schema_mcp_def(
    path: &'static str,
    format: &'static str,
    transports: &'static [McpTransport],
    notes: &'static [&'static str],
) -> McpTargetDef {
    McpTargetDef {
        path,
        format,
        transports,
        notes,
    }
}

// ---------------------------------------------------------------------------
// Specs — P0 (broadly used agents with documented skill/MCP layouts)
// ---------------------------------------------------------------------------

pub static SPECS: &[AgentSpec] = &[
    AgentSpec {
        id: "builtin.gemini-cli",
        key: "gemini-cli",
        name: "Gemini CLI",
        vendor: "Google",
        official_url: Some("https://geminicli.com/docs/cli/skills/"),
        detect_dirs: &[".gemini"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Gemini CLI discovers skills at session start; start a new session after changes."),
        skill_roots: &[".gemini/skills", ".agents/skills"],
        install_roots: &[".gemini/skills"],
        project_skill_roots: &[".gemini/skills", ".agents/skills"],
        mcp_targets: &[json_schema_mcp_def(
            ".gemini/settings.json",
            "json:mcpServers@gemini",
            JSON_STDIO_HTTP_SSE,
            &[
                "Gemini CLI reads mcpServers from ~/.gemini/settings.json.",
                "Native schema: stdio {command,args,env}; HTTP {httpUrl}; SSE {url}; no type field.",
            ],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.gemini/skills; project skills live in .gemini/skills.",
            "Gemini CLI also reads the shared ~/.agents/skills directory.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.opencode",
        key: "opencode",
        name: "OpenCode",
        vendor: "OpenCode",
        official_url: Some("https://opencode.ai/docs/"),
        detect_dirs: &[".config/opencode"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new OpenCode session to pick up skill changes."),
        skill_roots: &[".config/opencode/skills", ".agents/skills"],
        install_roots: &[".config/opencode/skills"],
        project_skill_roots: &[".opencode/skills", ".agents/skills"],
        mcp_targets: &[json_schema_mcp_def(
            ".config/opencode/opencode.json",
            "json:mcp@opencode",
            JSON_ALL,
            &[
                "OpenCode reads MCP servers from the mcp object in opencode.json / opencode.jsonc.",
                "Native schema: local {type:'local', command:[cmd,...args], environment}; remote {type:'remote', url, headers}.",
                "When opencode.jsonc exists it is preferred (OpenCode loads it last); comments are not preserved on rewrite.",
            ],
        )],
        mcp_path_candidates: &[
            ".config/opencode/opencode.jsonc",
            ".config/opencode/opencode.json",
        ],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.config/opencode/skills; project skills live in .opencode/skills.",
            "OpenCode stores MCP servers in its own typed schema (type: local/remote); the codec converts to/from the unified model.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.copilot-cli",
        key: "copilot-cli",
        name: "GitHub Copilot CLI",
        vendor: "GitHub",
        official_url: Some("https://docs.github.com/copilot/how-tos/copilot-cli"),
        detect_dirs: &[".copilot"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Copilot CLI reads skills when a session starts; start a new session after changes."),
        skill_roots: &[".copilot/skills", ".agents/skills"],
        install_roots: &[".copilot/skills"],
        project_skill_roots: &[".github/skills", ".agents/skills"],
        mcp_targets: &[json_schema_mcp_def(
            ".copilot/mcp-config.json",
            "json:mcpServers@copilot",
            JSON_STDIO_HTTP_SSE,
            &[
                "Copilot CLI reads mcpServers from ~/.copilot/mcp-config.json.",
                "Native schema: stdio needs type='local'; remote uses type='http'|'sse' with url/headers.",
            ],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.copilot/skills; project skills live in .github/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.cline",
        key: "cline",
        name: "Cline",
        vendor: "Cline",
        official_url: Some("https://cline.bot/"),
        detect_dirs: &[".cline", "Library/Application Support/Code/User/globalStorage/saoudrizwan.claude-dev"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Reload the VS Code window to pick up skill changes."),
        skill_roots: &[".agents/skills"],
        install_roots: &[".agents/skills"],
        project_skill_roots: &[".agents/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Cline consumes the shared .agents/skills convention; deploying to Cline writes the shared directory.",
            "Cline MCP settings live inside VS Code globalStorage; not declared because the file is IDE-state, not a stable user config.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.goose",
        key: "goose",
        name: "Goose",
        vendor: "Block",
        official_url: Some("https://block.github.io/goose/"),
        detect_dirs: &[".config/goose"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Restart the Goose session after changing skills."),
        skill_roots: &[".config/goose/skills"],
        install_roots: &[".config/goose/skills"],
        project_skill_roots: &[],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.config/goose/skills.",
            "Goose MCP extensions are stored in config.yaml; not declared because no YAML codec exists yet.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.crush",
        key: "crush",
        name: "Crush",
        vendor: "Charm",
        official_url: Some("https://github.com/charmbracelet/crush"),
        detect_dirs: &[".config/crush"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Crush session after changing skills."),
        skill_roots: &[".config/crush/skills"],
        install_roots: &[".config/crush/skills"],
        project_skill_roots: &[],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.config/crush/skills.",
            "Crush MCP configuration uses a custom JSON layout; not declared until a codec exists.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.kimi-code",
        key: "kimi-code",
        name: "Kimi Code",
        vendor: "Moonshot AI",
        official_url: Some("https://www.kimi.com/code"),
        detect_dirs: &[".kimi-code"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Kimi Code session after changing skills."),
        skill_roots: &[".kimi-code/skills"],
        install_roots: &[".kimi-code/skills"],
        project_skill_roots: &[".kimi-code/skills"],
        mcp_targets: &[json_mcp_def(
            ".kimi-code/mcp.json",
            JSON_STDIO_HTTP_SSE,
            &["Kimi Code reads mcpServers from ~/.kimi-code/mcp.json."],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.kimi-code/skills; project skills live in .kimi-code/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.minimax-code",
        key: "minimax-code",
        name: "MiniMax Code",
        vendor: "MiniMax",
        official_url: Some("https://www.minimax.io/"),
        detect_dirs: &[".minimax"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new MiniMax Code session after changing skills."),
        skill_roots: &[".minimax/skills", ".agents/skills"],
        install_roots: &[".minimax/skills"],
        project_skill_roots: &[".minimax/skills", ".agents/skills"],
        mcp_targets: &[json_mcp_def(
            ".minimax/mcp.json",
            JSON_STDIO_HTTP_SSE,
            &["MiniMax Code reads mcpServers from ~/.minimax/mcp.json."],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.minimax/skills; MiniMax Code also reads ~/.agents/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.codebuddy",
        key: "codebuddy",
        name: "CodeBuddy CLI",
        vendor: "Tencent",
        official_url: Some("https://www.codebuddy.ai/docs/cli"),
        detect_dirs: &[".codebuddy"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("CodeBuddy reloads skills on the next session."),
        skill_roots: &[".codebuddy/skills"],
        install_roots: &[".codebuddy/skills"],
        project_skill_roots: &[".codebuddy/skills"],
        mcp_targets: &[json_mcp_def(
            ".codebuddy/.mcp.json",
            JSON_STDIO_HTTP_SSE,
            &[
                "CodeBuddy reads the first existing of .mcp.json, mcp.json and ~/.codebuddy.json; AgentHub resolves the same order.",
            ],
        )],
        mcp_path_candidates: &[".codebuddy/.mcp.json", ".codebuddy/mcp.json", ".codebuddy.json"],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.codebuddy/skills; project skills live in .codebuddy/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.qoder",
        key: "qoder",
        name: "Qoder CLI",
        vendor: "Alibaba",
        official_url: Some("https://docs.qoder.com/cli"),
        detect_dirs: &[".qoder"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Qoder session after changing skills."),
        skill_roots: &[".qoder/skills", ".agents/skills"],
        install_roots: &[".qoder/skills"],
        project_skill_roots: &[".qoder/skills", ".agents/skills"],
        mcp_targets: &[json_mcp_def(
            ".qoder/settings.json",
            JSON_STDIO_HTTP_SSE,
            &["Qoder reads mcpServers from ~/.qoder/settings.json."],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.qoder/skills; project skills live in .qoder/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.qoder-cn",
        key: "qoder-cn",
        name: "Qoder CN",
        vendor: "Alibaba",
        official_url: Some("https://docs.qoder.cn/cli"),
        detect_dirs: &[".qoder-cn"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Qoder CN session after changing skills."),
        skill_roots: &[".qoder-cn/skills", ".agents/skills"],
        install_roots: &[".qoder-cn/skills"],
        project_skill_roots: &[".qoder/skills", ".agents/skills"],
        mcp_targets: &[json_mcp_def(
            ".qoder-cn/settings.json",
            JSON_STDIO_HTTP_SSE,
            &["Qoder CN reads mcpServers from ~/.qoder-cn/settings.json."],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Qoder CN shares the <project>/.qoder layout with Qoder; only the user config root differs.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.qwen-code",
        key: "qwen-code",
        name: "Qwen Code",
        vendor: "Alibaba",
        official_url: Some("https://qwenlm.github.io/qwen-code-docs/"),
        detect_dirs: &[".qwen"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Qwen Code session after changing skills."),
        skill_roots: &[".qwen/skills", ".agents/skills"],
        install_roots: &[".qwen/skills"],
        project_skill_roots: &[".qwen/skills", ".agents/skills"],
        mcp_targets: &[json_schema_mcp_def(
            ".qwen/settings.json",
            "json:mcpServers@gemini",
            JSON_STDIO_HTTP_SSE,
            &[
                "Qwen Code reads mcpServers from ~/.qwen/settings.json.",
                "Native schema: stdio {command,args,env}; HTTP {httpUrl}; SSE {url}; no type field.",
            ],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.qwen/skills and ~/.agents/skills; project skills live in .qwen/skills and .agents/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.iflow",
        key: "iflow",
        name: "iFlow CLI",
        vendor: "Ant Group",
        official_url: Some("https://platform.iflow.cn/"),
        detect_dirs: &[".iflow"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new iFlow session after changing skills."),
        skill_roots: &[".iflow/skills"],
        install_roots: &[".iflow/skills"],
        project_skill_roots: &[".iflow/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &["Global skills live in ~/.iflow/skills."],
        verified: false,
    },
    // -----------------------------------------------------------------------
    // Specs — P1 (newer harnesses / IDE agents)
    // -----------------------------------------------------------------------
    AgentSpec {
        id: "builtin.antigravity",
        key: "antigravity",
        name: "Antigravity",
        vendor: "Google",
        official_url: Some("https://antigravity.google/"),
        detect_dirs: &[
            ".gemini/antigravity",
            ".gemini/antigravity-cli",
            ".gemini/antigravity-ide",
            ".gemini/config",
        ],
        app_names: &["Antigravity.app"],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Restart Antigravity or reopen the workspace after changing skills."),
        skill_roots: &[".gemini/config/skills", ".gemini/antigravity/skills", ".agents/skills"],
        install_roots: &[".gemini/config/skills"],
        project_skill_roots: &[".agents/skills"],
        mcp_targets: &[json_mcp_def(
            ".gemini/config/mcp_config.json",
            JSON_STDIO_HTTP_SSE,
            &["Antigravity reads mcpServers from ~/.gemini/config/mcp_config.json."],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Antigravity uses ~/.gemini/config/skills; the legacy antigravity/skills root is scanned read-only.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.grok-build",
        key: "grok-build",
        name: "Grok Build",
        vendor: "xAI",
        official_url: Some("https://x.ai/"),
        detect_dirs: &[".grok"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Grok Build session after changing skills."),
        skill_roots: &[".grok/skills", ".agents/skills"],
        install_roots: &[".grok/skills"],
        project_skill_roots: &[".grok/skills", ".agents/skills"],
        mcp_targets: &[McpTargetDef {
            path: ".grok/config.toml",
            format: "toml:mcp_servers",
            transports: TOML_STDIO_SSE,
            notes: &["Grok Build uses [mcp_servers.<name>] tables in ~/.grok/config.toml."],
        }],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.grok/skills and ~/.agents/skills; project skills live in .grok/skills and .agents/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.pi",
        key: "pi",
        name: "Pi",
        vendor: "Earendil Works",
        official_url: Some("https://github.com/earendil-works/pi"),
        detect_dirs: &[".pi"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Pi session after changing skills."),
        skill_roots: &[".pi/agent/skills", ".agents/skills"],
        install_roots: &[".pi/agent/skills"],
        project_skill_roots: &[".pi/skills", ".agents/skills"],
        mcp_targets: &[json_mcp_def(
            ".pi/agent/mcp.json",
            JSON_STDIO_HTTP_STREAMABLE,
            &["Pi reads mcpServers from ~/.pi/agent/mcp.json (SSE is not supported by Pi)."],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.pi/agent/skills; project skills live in .pi/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.omp",
        key: "omp",
        name: "Oh My Pi",
        vendor: "Stencil Labs",
        official_url: Some("https://github.com/can1357/oh-my-pi"),
        detect_dirs: &[".omp"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Oh My Pi session after changing skills."),
        skill_roots: &[".omp/agent/skills", ".omp/agent/managed-skills", ".agents/skills"],
        install_roots: &[".omp/agent/skills"],
        project_skill_roots: &[".omp/skills", ".agents/skills"],
        mcp_targets: &[json_mcp_def(
            ".omp/agent/mcp.json",
            JSON_STDIO_HTTP_STREAMABLE,
            &["Oh My Pi reads mcpServers from ~/.omp/agent/mcp.json."],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.omp/agent/skills; project skills live in .omp/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.hermes",
        key: "hermes",
        name: "Hermes Agent",
        vendor: "Nous Research",
        official_url: Some("https://hermes-agent.nousresearch.com/docs/"),
        detect_dirs: &[".hermes"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Reload Hermes or start a new session after changing skills."),
        skill_roots: &[".hermes/skills", ".hermes/skills/local"],
        install_roots: &[".hermes/skills"],
        project_skill_roots: &[],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Hermes walks ~/.hermes/skills recursively; AgentHub scans the root and local/ folder.",
            "Hermes MCP servers live in config.yaml; not declared because no YAML codec exists yet.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.openclaw",
        key: "openclaw",
        name: "OpenClaw",
        vendor: "OpenClaw",
        official_url: Some("https://openclaw.ai/"),
        detect_dirs: &[".openclaw"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Reload the OpenClaw gateway/workspace after changing skills."),
        skill_roots: &[
            ".openclaw/skills",
            ".openclaw/workspace/skills",
            ".agents/skills",
        ],
        install_roots: &[".openclaw/skills"],
        project_skill_roots: &[".agents/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.openclaw/skills; workspace skills live under the workspace and .agents/skills.",
            "OpenClaw MCP servers are stored in a JSON5 config with shorthand syntax; not declared until a codec exists.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.windsurf",
        key: "windsurf",
        name: "Windsurf",
        vendor: "Cognition",
        official_url: Some("https://windsurf.com/"),
        detect_dirs: &[".codeium/windsurf", ".devin/extensions"],
        app_names: &["Windsurf.app"],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Restart Windsurf or open a new Cascade session after changes."),
        skill_roots: &[".codeium/windsurf/skills", ".agents/skills"],
        install_roots: &[".codeium/windsurf/skills"],
        project_skill_roots: &[".devin/skills", ".windsurf/skills"],
        mcp_targets: &[json_schema_mcp_def(
            ".codeium/windsurf/mcp_config.json",
            "json:mcpServers@windsurf",
            JSON_STDIO_HTTP_SSE,
            &[
                "Windsurf reads mcpServers from ~/.codeium/windsurf/mcp_config.json.",
                "Native schema: stdio {command,args,env}; remote uses serverUrl + headers.",
            ],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Global skills live in ~/.codeium/windsurf/skills; project skills live in .devin/skills or .windsurf/skills.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.kiro",
        key: "kiro",
        name: "Kiro CLI",
        vendor: "AWS",
        official_url: Some("https://kiro.dev/"),
        detect_dirs: &[".kiro"],
        app_names: &["Kiro.app"],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Kiro session after changing skills."),
        skill_roots: &[".kiro/skills"],
        install_roots: &[".kiro/skills"],
        project_skill_roots: &[".kiro/skills"],
        mcp_targets: &[json_mcp_def(
            ".kiro/settings/mcp.json",
            JSON_STDIO_HTTP_SSE,
            &["Kiro reads mcpServers from ~/.kiro/settings/mcp.json."],
        )],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &["Global and project skills live in .kiro/skills."],
        verified: false,
    },
    AgentSpec {
        id: "builtin.droid",
        key: "droid",
        name: "Droid",
        vendor: "Factory",
        official_url: Some("https://factory.ai/"),
        detect_dirs: &[".factory"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Droid session after changing skills."),
        skill_roots: &[".factory/skills"],
        install_roots: &[".factory/skills"],
        project_skill_roots: &[".factory/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &["Global skills live in ~/.factory/skills."],
        verified: false,
    },
    AgentSpec {
        id: "builtin.amp",
        key: "amp",
        name: "Amp",
        vendor: "Sourcegraph",
        official_url: Some("https://ampcode.com/"),
        detect_dirs: &[".config/agents"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Start a new Amp session after changing skills."),
        skill_roots: &[".config/agents/skills"],
        install_roots: &[".config/agents/skills"],
        project_skill_roots: &[],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Amp reads skills from ~/.config/agents/skills (shared with other tools that follow this convention).",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.openhands",
        key: "openhands",
        name: "OpenHands",
        vendor: "All Hands AI",
        official_url: Some("https://www.all-hands.dev/"),
        detect_dirs: &[".openhands"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Restart OpenHands after changing skills."),
        skill_roots: &[".openhands/skills"],
        install_roots: &[".openhands/skills"],
        project_skill_roots: &[".openhands/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &["Skills live in ~/.openhands/skills."],
        verified: false,
    },
    AgentSpec {
        id: "builtin.warp",
        key: "warp",
        name: "Warp",
        vendor: "Warp",
        official_url: Some("https://www.warp.dev/"),
        detect_dirs: &[".warp"],
        app_names: &["Warp.app"],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Reload Warp sessions after changing skills."),
        skill_roots: &[".agents/skills"],
        install_roots: &[".agents/skills"],
        project_skill_roots: &[".agents/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Warp consumes the shared .agents/skills convention; deploying to Warp writes that shared directory.",
        ],
        verified: false,
    },
    AgentSpec {
        id: "builtin.kilo-code",
        key: "kilo-code",
        name: "Kilo Code",
        vendor: "Kilo",
        official_url: Some("https://kilocode.ai/"),
        detect_dirs: &[".kilocode"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Reload the VS Code window to pick up skill changes."),
        skill_roots: &[".kilocode/skills"],
        install_roots: &[".kilocode/skills"],
        project_skill_roots: &[".kilocode/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &["Skills live in ~/.kilocode/skills."],
        verified: false,
    },
    AgentSpec {
        id: "builtin.roo-code",
        key: "roo-code",
        name: "Roo Code",
        vendor: "Roo",
        official_url: Some("https://roocode.com/"),
        detect_dirs: &[".roo"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Reload the VS Code window to pick up skill changes."),
        skill_roots: &[".roo/skills"],
        install_roots: &[".roo/skills"],
        project_skill_roots: &[".roo/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &["Skills live in ~/.roo/skills."],
        verified: false,
    },
    AgentSpec {
        id: "builtin.continue",
        key: "continue",
        name: "Continue",
        vendor: "Continue",
        official_url: Some("https://www.continue.dev/"),
        detect_dirs: &[".continue"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unverified,
        restart_note: Some("Reload the IDE window to pick up skill changes."),
        skill_roots: &[".continue/skills"],
        install_roots: &[".continue/skills"],
        project_skill_roots: &[".continue/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Skills live in ~/.continue/skills.",
            "Continue MCP configuration lives in config.yaml; not declared because no YAML codec exists yet.",
        ],
        verified: false,
    },
    // -----------------------------------------------------------------------
    // Specs — P2 (shared .agents standard; long-tail coverage without a
    // dedicated adapter)
    // -----------------------------------------------------------------------
    AgentSpec {
        id: "builtin.agents-shared",
        key: "agents-shared",
        name: "Shared Agent Skills (.agents)",
        vendor: "Open convention",
        official_url: None,
        detect_dirs: &[".agents"],
        app_names: &[],
        symlink_support: SymlinkSupport::Unverified,
        plugin_support: PluginSupport::Unsupported,
        restart_note: Some("Restart or start a new session in the consuming agent after changing shared skills."),
        skill_roots: &[".agents/skills"],
        install_roots: &[".agents/skills"],
        project_skill_roots: &[".agents/skills"],
        mcp_targets: &[],
        mcp_path_candidates: &[],
        project_mcp_targets: &[],
        notes: &[
            "Shared convention read by many agents (Codex, DSH, Gemini CLI, Qwen Code, Cline, Warp and others).",
            "Deploying here makes a skill visible to every agent that follows ~/.agents/skills; it is not a specific app.",
        ],
        verified: false,
    },
];

pub fn declarative_adapters() -> Vec<Box<dyn AgentAdapter>> {
    SPECS.iter().map(|spec| Box::new(SpecAdapter(spec)) as Box<dyn AgentAdapter>).collect()
}
