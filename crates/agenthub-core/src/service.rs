//! High-level AgentHub service. This is the single implementation used by both
//! the Tauri command layer and the CLI.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::adapters::{all_adapters, find_adapter, AgentAdapter};
use crate::db::{
    AgentRow, Database, InstallationRow, McpRow, ProfileRow, StackDetectionRow, StackItemRow,
    StackRefreshPlan, SubscriptionRow,
};
use crate::error::{Error, Result};
use crate::library::{self, Library};
use crate::money;
use crate::optimizer;
use crate::model::*;
use crate::ops::{
    approval_expiry_from_now, current_target_hash, plan_digest, Executor, APPROVAL_TTL_MINUTES,
};
use crate::scan;
use crate::skill::{self, StagingDir};
use crate::util;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

thread_local! {
    /// Depth of runtime-lock leases on the current thread. GUI and CLI both
    /// funnel every operation through one `AgentHub` behind a mutex, so
    /// operations on one thread never overlap; the counter lets already-locked
    /// entry points call other locking helpers (e.g. `sync_agents`) without
    /// re-acquiring the flock. A counter (not a bool) is required because
    /// nested leases drop in inner-first order.
    static RUNTIME_HELD: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Owns the runtime lock for one mutating operation. Dropping it releases the
/// flock (if this thread acquired it) and clears the thread-local flag.
pub(crate) struct RuntimeLease {
    guard: Option<crate::runtime::RuntimeGuard>,
}

impl Drop for RuntimeLease {
    fn drop(&mut self) {
        drop(self.guard.take());
        RUNTIME_HELD.with(|held| held.set(held.get().saturating_sub(1)));
    }
}

#[derive(Debug, Clone)]
pub struct CoreConfig {
    /// The user's home directory (or a test fixture home).
    pub home: PathBuf,
    /// AgentHub metadata directory (`~/.agenthub`).
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub default_library_root: PathBuf,
}

impl CoreConfig {
    pub fn resolve() -> Result<Self> {
        let home = match std::env::var_os("AGENTHUB_HOME") {
            Some(value) => PathBuf::from(value),
            None => dirs::home_dir().ok_or_else(|| Error::msg("cannot resolve home directory"))?,
        };
        let data_dir = match std::env::var_os("AGENTHUB_DATA_DIR") {
            Some(value) => PathBuf::from(value),
            None => home.join(".agenthub"),
        };
        Ok(CoreConfig {
            home,
            db_path: data_dir.join("agenthub.db"),
            default_library_root: data_dir.clone(),
            data_dir,
        })
    }

    pub fn for_home(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        let data_dir = home.join(".agenthub");
        CoreConfig {
            db_path: data_dir.join("agenthub.db"),
            default_library_root: data_dir.clone(),
            home,
            data_dir,
        }
    }
}

pub struct AgentHub {
    config: CoreConfig,
    db: Database,
    /// Serializes writes originating from the UI process.
    write_lock: Mutex<()>,
}

impl AgentHub {
    pub fn open(config: CoreConfig) -> Result<Self> {
        fs::create_dir_all(&config.data_dir)?;
        let db = Database::open(&config.db_path)?;
        let hub = AgentHub {
            config,
            db,
            write_lock: Mutex::new(()),
        };
        hub.seed_defaults()?;
        let library = hub.library()?;
        library.init()?;
        hub.sync_agents()?;
        hub.seed_profiles()?;
        Ok(hub)
    }

    pub fn db(&self) -> &Database {
        &self.db
    }

    pub fn config(&self) -> &CoreConfig {
        &self.config
    }

    pub fn home(&self) -> &Path {
        &self.config.home
    }

    pub fn app_version(&self) -> &'static str {
        APP_VERSION
    }

    pub fn library(&self) -> Result<Library> {
        let root = self
            .db
            .get_setting("library_root")?
            .map(PathBuf::from)
            .unwrap_or_else(|| self.config.default_library_root.clone());
        Ok(Library::new(root))
    }

    fn seed_defaults(&self) -> Result<()> {
        let data_dir = self.config.data_dir.to_string_lossy().to_string();
        let defaults: &[(&str, String)] = &[
            ("library_root", data_dir),
            ("default_strategy", "copy".to_string()),
            ("language", "zh".to_string()),
            ("theme", "system".to_string()),
            ("scan_on_startup", "true".to_string()),
            ("project_roots", "[]".to_string()),
            ("initialized", "false".to_string()),
            ("git_import_enabled", "true".to_string()),
        ];
        for (key, value) in defaults {
            if self.db.get_setting(key)?.is_none() {
                self.db.set_setting(key, value)?;
            }
        }
        Ok(())
    }

    // -- agents ------------------------------------------------------------

    pub fn sync_agents(&self) -> Result<()> {
        let home = &self.config.home;
        // Change detection first: in steady state this is a pure read and
        // must not take the runtime lock (read paths such as `list_agents`
        // call this on every refresh). Only an actual change upgrades the
        // call into a locked mutation.
        let mut pending: Vec<(Box<dyn AgentAdapter>, AgentRecord, AgentStatus)> = Vec::new();
        for adapter in all_adapters() {
            let detection = adapter.detect(home);
            let existing = self.db.get_agent_by_key(adapter.key())?;
            let now = util::now();
            let record = AgentRecord {
                id: existing
                    .as_ref()
                    .map(|row| row.id.clone())
                    .unwrap_or_else(|| format!("agent-{}", adapter.key())),
                key: adapter.key().to_string(),
                name: adapter.name().to_string(),
                vendor: adapter.vendor().to_string(),
                adapter_id: adapter.id().to_string(),
                app_path: detection
                    .app_path
                    .as_ref()
                    .map(|path| path.to_string_lossy().to_string()),
                home_path: detection
                    .home_path
                    .as_ref()
                    .map(|path| path.to_string_lossy().to_string()),
                custom_skill_roots: existing
                    .as_ref()
                    .map(|row| row.custom_skill_roots.clone())
                    .unwrap_or_default(),
                notes: detection.notes,
                created_at: existing
                    .as_ref()
                    .map(|row| row.created_at.clone())
                    .unwrap_or_else(|| now.clone()),
                updated_at: now,
            };
            let changed = existing.as_ref().is_none_or(|row| {
                row.app_path != record.app_path
                    || row.home_path != record.home_path
                    || row.notes != record.notes
                    || row.name != record.name
                    || row.vendor != record.vendor
                    || row.adapter_id != record.adapter_id
            });
            if changed {
                pending.push((adapter, record, detection.status));
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        let _runtime = self.runtime_guard()?;
        for (adapter, record, status) in pending {
            self.db.upsert_agent(&record)?;
            self.seed_agent_evidence(&*adapter, &record, status)?;
        }
        Ok(())
    }

    /// Acquire the cross-process runtime lock for one mutating operation.
    /// Re-entrant per thread via [`RUNTIME_HELD`]; read-only paths must not
    /// call this.
    pub(crate) fn runtime_guard(&self) -> Result<RuntimeLease> {
        if RUNTIME_HELD.with(std::cell::Cell::get) > 0 {
            RUNTIME_HELD.with(|held| held.set(held.get() + 1));
            return Ok(RuntimeLease { guard: None });
        }
        let guard = crate::runtime::acquire(&self.config.data_dir, crate::runtime::RuntimeKind::detect())?;
        RUNTIME_HELD.with(|held| held.set(held.get() + 1));
        Ok(RuntimeLease {
            guard: Some(guard),
        })
    }

    /// Record conservative per-feature evidence for an agent. Read-side facts
    /// observed on this machine become `verified_config`; every write/execute
    /// feature starts as `unverified` until an authorized real-host test
    /// produces runtime evidence. This is the Phase 0/1 evidence baseline.
    fn seed_agent_evidence(
        &self,
        adapter: &dyn AgentAdapter,
        record: &AgentRecord,
        status: AgentStatus,
    ) -> Result<()> {
        let installed = matches!(
            status,
            AgentStatus::Installed | AgentStatus::VerificationRequired
        );
        let skill_roots = adapter.skill_roots(&self.config.home);
        let roots_exist = skill_roots.iter().any(|path| path.is_dir());
        let mcp_targets = adapter.mcp_target_specs(&self.config.home);
        let mcp_exist = mcp_targets.iter().any(|target| target.path.exists());
        let plugin_manageable = matches!(
            adapter.plugin_support(),
            PluginSupport::NativeManaged | PluginSupport::FileManaged
        );
        let feature = |feature_key: &str,
                       support_state: &str,
                       evidence_level: &str,
                       notes: String| {
            crate::db::AdapterEvidenceRow {
                id: util::new_id(),
                agent_key: record.key.clone(),
                feature_key: feature_key.to_string(),
                support_state: support_state.to_string(),
                evidence_level: evidence_level.to_string(),
                source_url: Some("docs/evidence/phase0/agents/07_FEATURE_PROBES.md".to_string()),
                tested_at: Some(util::now()),
                agent_version: None,
                adapter_version: crate::adapters::suite_version().to_string(),
                notes: Some(notes),
            }
        };
        let mut rows = Vec::new();
        rows.push(feature(
            "detect",
            if installed { "verified_config" } else { "unverified" },
            if installed { "verified_config" } else { "unverified" },
            format!("detection status: {:?}", status),
        ));
        rows.push(feature(
            "read_skills",
            if roots_exist { "verified_config" } else { "unverified" },
            if roots_exist { "verified_config" } else { "unverified" },
            format!("{} candidate skill root(s)", skill_roots.len()),
        ));
        rows.push(feature(
            "read_mcp",
            if mcp_exist { "verified_config" } else { "unverified" },
            if mcp_exist { "verified_config" } else { "unverified" },
            format!("{} candidate MCP target(s)", mcp_targets.len()),
        ));
        rows.push(feature(
            "read_plugins",
            if plugin_manageable { "verified_config" } else { "unverified" },
            if plugin_manageable { "verified_config" } else { "unverified" },
            format!("plugin support: {:?}", adapter.plugin_support()),
        ));
        for key in [
            "write_skills",
            "write_mcp",
            "read_rules",
            "write_rules",
            "model_config",
            "manage_plugins",
            "execute",
            "observe_usage",
            "hot_reload",
        ] {
            rows.push(feature(key, "unverified", "unverified", "not verified on this machine".to_string()));
        }
        for row in rows {
            self.db.upsert_adapter_evidence(&row)?;
        }
        Ok(())
    }

    /// Per-feature capability evidence for one agent instance.
    pub fn agent_inspect(&self, agent_id: &str) -> Result<AgentInspection> {
        let row = self
            .db
            .get_agent(agent_id)?
            .ok_or_else(|| Error::not_found(format!("agent {agent_id} does not exist")))?;
        let capabilities = self.db.list_adapter_evidence(&row.key)?;
        Ok(AgentInspection {
            agent_id: row.id.clone(),
            agent_key: row.key.clone(),
            capabilities,
            inspected_at: util::now(),
        })
    }

    pub fn list_operation_steps(&self, operation_id: &str) -> Result<Vec<OperationStepView>> {
        self.db.list_operation_steps(operation_id)
    }

    pub fn integrity_report(&self) -> Result<IntegrityReport> {
        self.db.integrity_check()
    }

    /// Recover a failed/partial operation by restoring only journals whose
    /// current content still matches what this operation wrote.
    pub fn recover_operation(&self, operation_id: &str) -> Result<RecoveryReport> {
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        let executor = Executor {
            db: &self.db,
            library: &self.library()?,
        };
        executor.recover(operation_id)
    }

    pub fn list_agents(&self) -> Result<Vec<AgentView>> {
        self.sync_agents()?;
        let project_roots = self.project_roots()?;
        let home = &self.config.home;
        let mut out = Vec::new();
        for row in self.db.list_agents()? {
            let adapter = find_adapter(&row.adapter_id)
                .or_else(|| find_adapter(&row.key))
                .ok_or_else(|| Error::msg(format!("unknown adapter '{}'", row.adapter_id)))?;
            let detection = adapter.detect(home);
            let record = row.to_model();
            let mut roots = adapter.resolved_skill_roots(home, Some(&record));
            for project in &project_roots {
                for path in adapter.project_skill_roots(project) {
                    if roots.iter().any(|root| root.path == path) {
                        continue;
                    }
                    roots.push(crate::adapters::SkillRootSpec {
                        path,
                        scope: Scope::Project,
                        source: "project".to_string(),
                    });
                }
            }
            let scan_rows = self.db.list_scan_results(&row.id)?;
            let mut counts: HashMap<String, usize> = HashMap::new();
            for scan_row in &scan_rows {
                if let Ok(discovered) =
                    serde_json::from_str::<DiscoveredSkill>(&scan_row.payload)
                {
                    *counts.entry(discovered.root).or_insert(0) += 1;
                }
            }
            let skill_roots: Vec<SkillRoot> = roots
                .iter()
                .map(|root| {
                    root.to_model(
                        counts
                            .get(root.path.to_string_lossy().as_ref())
                            .copied()
                            .unwrap_or(0),
                    )
                })
                .collect();
            let mut mcp_specs = adapter.resolved_mcp_targets(home);
            for project in &project_roots {
                for spec in adapter.project_mcp_target_specs(project) {
                    if !mcp_specs.iter().any(|item| item.path == spec.path) {
                        mcp_specs.push(spec);
                    }
                }
            }
            let mcp_targets: Vec<McpTarget> =
                mcp_specs.iter().map(|spec| spec.to_model()).collect();
            let installations = self.db.list_installations_for_agent(&row.id)?;
            out.push(AgentView {
                id: row.id.clone(),
                key: row.key.clone(),
                name: row.name.clone(),
                vendor: row.vendor.clone(),
                adapter_id: row.adapter_id.clone(),
                status: detection.status,
                app_path: row.app_path.clone(),
                home_path: row.home_path.clone(),
                custom_skill_roots: row.custom_skill_roots.clone(),
                detected_at: Some(row.updated_at.clone()),
                last_scan_at: self.db.latest_scan_at(&row.id)?,
                skill_roots,
                mcp_targets,
                plugin_support: adapter.plugin_support(),
                symlink_support: adapter.symlink_support(),
                support_level: adapter.support_level(),
                notes: detection.notes,
                skill_count: scan_rows
                    .iter()
                    .filter(|row| row.status == "ok")
                    .count(),
                installed_skill_count: installations.len(),
            });
        }
        Ok(out)
    }

    pub fn update_agent_paths(&self, update: AgentPathUpdate) -> Result<AgentView> {
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        let row = self
            .db
            .get_agent(&update.agent_id)?
            .ok_or_else(|| Error::not_found("agent does not exist"))?;
        let mut record = row.to_model();
        if let Some(app_path) = &update.app_path {
            if !app_path.trim().is_empty() {
                record.app_path = Some(app_path.clone());
            }
        }
        if let Some(home_path) = &update.home_path {
            if !home_path.trim().is_empty() {
                record.home_path = Some(home_path.clone());
            }
        }
        for root in &update.custom_skill_roots {
            let path = PathBuf::from(root);
            if !path.is_absolute() {
                return Err(Error::msg(format!(
                    "custom skill root must be an absolute path: {root}"
                )));
            }
        }
        record.custom_skill_roots = update.custom_skill_roots;
        record.updated_at = util::now();
        self.db.update_agent_paths(&record)?;
        self.list_agents()?
            .into_iter()
            .find(|agent| agent.id == update.agent_id)
            .ok_or_else(|| Error::not_found("agent does not exist"))
    }

    pub fn project_roots(&self) -> Result<Vec<PathBuf>> {
        let raw = self
            .db
            .get_setting("project_roots")?
            .unwrap_or_else(|| "[]".to_string());
        let paths: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
        Ok(paths.into_iter().map(PathBuf::from).collect())
    }

    pub fn set_project_roots(&self, roots: Vec<String>) -> Result<Vec<String>> {
        let _runtime = self.runtime_guard()?;
        let mut valid = Vec::new();
        for root in roots {
            let path = PathBuf::from(&root);
            if !path.is_dir() {
                return Err(Error::not_found(format!(
                    "project root does not exist: {}",
                    path.display()
                )));
            }
            valid.push(path.to_string_lossy().to_string());
        }
        valid.sort();
        valid.dedup();
        self.db
            .set_setting("project_roots", &serde_json::to_string(&valid)?)?;
        Ok(valid)
    }

    // -- settings ----------------------------------------------------------

    pub fn settings(&self) -> Result<AppSettings> {
        let library_root = self
            .db
            .get_setting("library_root")?
            .unwrap_or_else(|| self.config.default_library_root.to_string_lossy().to_string());
        let strategy = InstallStrategy::parse(
            &self
                .db
                .get_setting("default_strategy")?
                .unwrap_or_else(|| "copy".to_string()),
        );
        Ok(AppSettings {
            library_root,
            default_strategy: strategy,
            language: self
                .db
                .get_setting("language")?
                .unwrap_or_else(|| "zh".to_string()),
            theme: self
                .db
                .get_setting("theme")?
                .unwrap_or_else(|| "system".to_string()),
            scan_on_startup: self
                .db
                .get_setting("scan_on_startup")?
                .map(|value| value == "true")
                .unwrap_or(true),
            git_import_enabled: self
                .db
                .get_setting("git_import_enabled")?
                .map(|value| value == "true")
                .unwrap_or(true),
            keychain_available: Path::new("/usr/bin/security").exists(),
            database_path: self.db.path().to_string_lossy().to_string(),
            app_version: APP_VERSION.to_string(),
            initialized: self
                .db
                .get_setting("initialized")?
                .map(|value| value == "true")
                .unwrap_or(false),
        })
    }

    pub fn update_settings(&self, update: SettingsUpdate) -> Result<AppSettings> {
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        if let Some(root) = &update.library_root {
            self.change_library_root(Path::new(root))?;
        }
        if let Some(strategy) = update.default_strategy {
            self.db.set_setting("default_strategy", strategy.as_str())?;
        }
        if let Some(language) = &update.language {
            if language != "zh" && language != "en" && language != "system" {
                return Err(Error::msg("language must be zh, en or system"));
            }
            self.db.set_setting("language", language)?;
        }
        if let Some(theme) = &update.theme {
            if !["system", "light", "dark"].contains(&theme.as_str()) {
                return Err(Error::msg("theme must be system, light or dark"));
            }
            self.db.set_setting("theme", theme)?;
        }
        if let Some(scan_on_startup) = update.scan_on_startup {
            self.db
                .set_setting("scan_on_startup", if scan_on_startup { "true" } else { "false" })?;
        }
        self.settings()
    }

    pub fn mark_initialized(&self) -> Result<AppSettings> {
        let _runtime = self.runtime_guard()?;
        self.db.set_setting("initialized", "true")?;
        self.settings()
    }

    fn change_library_root(&self, new_root: &Path) -> Result<()> {
        let current = self.library()?.root().to_path_buf();
        if util::same_path(&current, new_root) {
            return Ok(());
        }
        if new_root.starts_with(&current) || current.starts_with(new_root) {
            return Err(Error::msg(
                "the new library location cannot be inside the current one (or vice versa)",
            ));
        }
        library::validate_new_root(new_root)?;
        let new_library = Library::new(new_root);
        new_library.init()?;
        // `validate_new_root` guarantees the new root is empty before we touch
        // it, so any failure below can safely roll back by removing what we
        // created there — a half-copied library must not survive as a silent
        // orphan (and would also make retrying the same path fail the
        // "directory must be empty" check).
        let rollback_new_root = |err: crate::error::Error| -> crate::error::Error {
            let _ = fs::remove_dir_all(new_root);
            err
        };
        if current.exists() {
            let has_content = fs::read_dir(&current)
                .map(|mut entries| entries.next().is_some())
                .unwrap_or(false);
            if has_content {
                util::copy_dir(&current, new_root).map_err(rollback_new_root)?;
            }
        }
        self.db
            .set_setting("library_root", &new_root.to_string_lossy())
            .map_err(rollback_new_root)?;
        Ok(())
    }

    // -- scanning ----------------------------------------------------------

    pub fn scan(&self) -> Result<ScanReport> {
        self.sync_agents()?;
        let home = self.config.home.clone();
        let project_roots = self.project_roots()?;
        let mut agents: Vec<(AgentRecord, Box<dyn AgentAdapter>)> = Vec::new();
        for row in self.db.list_agents()? {
            let adapter = find_adapter(&row.adapter_id)
                .or_else(|| find_adapter(&row.key))
                .ok_or_else(|| Error::msg(format!("unknown adapter '{}'", row.adapter_id)))?;
            agents.push((row.to_model(), adapter));
        }
        let report = scan::scan_agents(&self.db, &agents, &home, &project_roots)?;
        self.db.set_setting("last_scan_at", &report.scanned_at)?;
        Ok(report)
    }

    // -- skills ------------------------------------------------------------

    pub fn list_skills(&self) -> Result<Vec<Skill>> {
        let mut out = Vec::new();
        for capability in self.db.list_capabilities("skill")? {
            out.push(self.build_skill(&capability)?);
        }
        out.sort_by_key(|a| a.name.to_lowercase());
        Ok(out)
    }

    fn build_skill(&self, capability: &crate::db::CapabilityRow) -> Result<Skill> {
        let Some(current_version_id) = capability.current_version_id.clone() else {
            return Err(Error::msg(format!(
                "skill {} has no current version",
                capability.name
            )));
        };
        let version = self
            .db
            .get_version(&current_version_id)?
            .ok_or_else(|| Error::not_found("current version is missing"))?;
        let installations = self.db.list_installations_for_capability(&capability.id)?;
        let mut views = Vec::new();
        for row in &installations {
            views.push(self.installation_view(row)?);
        }
        let drift_count = views.iter().filter(|view| view.drift).count();
        let update_available = installations
            .iter()
            .any(|row| row.version_id.as_deref() != Some(current_version_id.as_str()));
        Ok(Skill {
            id: capability.id.clone(),
            slug: capability.slug.clone(),
            name: capability.name.clone(),
            description: capability.description.clone(),
            version: version.version_label.clone(),
            content_hash: version.content_hash.clone(),
            tags: capability.tags.clone(),
            license: capability.license.clone(),
            source: self.db.get_source(&capability.id)?,
            current_version_id,
            size_bytes: version.size_bytes,
            file_count: version.file_count,
            created_at: capability.created_at.clone(),
            updated_at: capability.updated_at.clone(),
            installations: views,
            update_available,
            drift_count,
            conflict: None,
        })
    }

    pub fn get_skill(&self, id: &str) -> Result<SkillDetail> {
        let capability = self
            .db
            .get_capability(id)?
            .ok_or_else(|| Error::not_found("skill does not exist"))?;
        if capability.kind != "skill" {
            return Err(Error::msg("capability is not a skill"));
        }
        let skill = self.build_skill(&capability)?;
        let versions = self
            .db
            .list_versions(&capability.id)?
            .into_iter()
            .map(|row| self.version_model(&row, &skill.current_version_id))
            .collect();
        let current = self
            .db
            .get_version(&skill.current_version_id)?
            .ok_or_else(|| Error::not_found("current version is missing"))?;
        let manifest: serde_json::Value =
            serde_json::from_str(&current.manifest).unwrap_or(serde_json::json!({}));
        let files = skill::find_skill_dirs(Path::new(&current.storage_path));
        let file_entries = if files.len() == 1 {
            skill::read_skill_dir(&files[0])
                .map(|parsed| parsed.files)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(SkillDetail {
            skill,
            versions,
            files: file_entries,
            skill_md: current.skill_md.clone(),
            manifest,
        })
    }

    fn version_model(
        &self,
        row: &crate::db::VersionRow,
        current_version_id: &str,
    ) -> CapabilityVersion {
        CapabilityVersion {
            id: row.id.clone(),
            capability_id: row.capability_id.clone(),
            version_label: row.version_label.clone(),
            content_hash: row.content_hash.clone(),
            storage_path: row.storage_path.clone(),
            size_bytes: row.size_bytes,
            file_count: row.file_count,
            notes: row.notes.clone(),
            created_at: row.created_at.clone(),
            is_current: row.id == current_version_id,
        }
    }

    fn installation_view(&self, row: &InstallationRow) -> Result<InstallationView> {
        let agent = self
            .db
            .get_agent(&row.agent_id)?
            .ok_or_else(|| Error::not_found("installation agent is missing"))?;
        let version = match &row.version_id {
            Some(version_id) => self.db.get_version(version_id)?,
            None => None,
        };
        let target = PathBuf::from(&row.target_path);
        let current = current_target_hash(&target);
        let mut warnings = Vec::new();
        let missing = fs::symlink_metadata(&target).is_err();
        let drift = if missing {
            false
        } else if row.kind == "mcp" {
            // For MCP, content_hash covers the managed entry while metadata
            // stores the hash of the whole config file at write time.
            let file_hash = serde_json::from_str::<serde_json::Value>(&row.metadata)
                .ok()
                .and_then(|value| value.get("fileHash").and_then(|hash| hash.as_str()).map(str::to_string));
            match (current, file_hash) {
                (Some(current), Some(recorded)) => current != recorded,
                _ => false,
            }
        } else {
            match (&current, &row.content_hash) {
                (Some(current), Some(recorded)) => current != recorded,
                (None, _) => false,
                (Some(_), None) => true,
            }
        };
        if missing {
            warnings.push("The deployed directory no longer exists.".to_string());
        } else if drift {
            warnings.push("The deployed content was modified outside AgentHub.".to_string());
        }
        Ok(InstallationView {
            id: row.id.clone(),
            capability_id: row.capability_id.clone().unwrap_or_default(),
            version_id: row.version_id.clone().unwrap_or_default(),
            version_label: version
                .as_ref()
                .map(|version| version.version_label.clone())
                .unwrap_or_default(),
            agent_id: row.agent_id.clone(),
            agent_key: agent.key.clone(),
            agent_name: agent.name.clone(),
            scope: Scope::parse(&row.scope),
            strategy: InstallStrategy::parse(&row.strategy),
            target_path: row.target_path.clone(),
            state: if missing {
                InstallationState::Missing
            } else if drift {
                InstallationState::Conflict
            } else {
                InstallationState::parse(&row.state)
            },
            content_hash: row.content_hash.clone(),
            installed_at: row.installed_at.clone(),
            verified_at: row.verified_at.clone(),
            last_check_at: row.last_check_at.clone(),
            drift,
            warnings,
        })
    }

    // -- import ------------------------------------------------------------

    pub fn import_skill(&self, request: ImportRequest) -> Result<ImportResult> {
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        let library = self.library()?;
        library.init()?;
        let staging = StagingDir::create(&library.staging_root())?;
        let mut warnings = Vec::new();

        let (source_dir, source_type, uri, reference) = match &request.source {
            ImportSource::Folder { path } => {
                let dir = self.resolve_skill_folder(Path::new(path), &mut warnings)?;
                (
                    dir,
                    "folder".to_string(),
                    path.clone(),
                    None::<String>,
                )
            }
            ImportSource::AgentDir { agent_id, path } => {
                let agent = self
                    .db
                    .get_agent(agent_id)?
                    .ok_or_else(|| Error::not_found("agent does not exist"))?;
                let dir = self.resolve_skill_folder(Path::new(path), &mut warnings)?;
                (
                    dir,
                    "agent_dir".to_string(),
                    path.clone(),
                    Some(agent.key),
                )
            }
            ImportSource::SkillMd { path } => {
                let file = Path::new(path);
                if !file.is_file() {
                    return Err(Error::not_found(format!(
                        "SKILL.md does not exist: {}",
                        file.display()
                    )));
                }
                let dir = staging.path().join("single");
                fs::create_dir_all(&dir)?;
                fs::copy(file, dir.join("SKILL.md"))?;
                (dir, "skill_md".to_string(), path.clone(), None)
            }
            ImportSource::Archive { path } => {
                let archive = Path::new(path);
                if !archive.is_file() {
                    return Err(Error::not_found(format!(
                        "archive does not exist: {}",
                        archive.display()
                    )));
                }
                let extracted = skill::extract_archive(archive, staging.path())?;
                let candidates = skill::find_skill_dirs_recursive(&extracted, 4);
                let dir = self.pick_candidate(candidates, request.skill_path.as_deref(), &extracted)?;
                (dir, "zip".to_string(), path.clone(), None)
            }
            ImportSource::Git { url, reference } => {
                if !self
                    .db
                    .get_setting("git_import_enabled")?
                    .map(|value| value == "true")
                    .unwrap_or(true)
                {
                    return Err(Error::unsupported("git import is disabled in settings"));
                }
                let repo = skill::clone_git(url, reference.as_deref(), staging.path())?;
                let candidates = skill::find_skill_dirs_recursive(&repo, 3);
                let dir = self.pick_candidate(candidates, request.skill_path.as_deref(), &repo)?;
                (dir, "git".to_string(), url.clone(), reference.clone())
            }
        };

        let parsed = skill::read_skill_dir(&source_dir)?;
        warnings.extend(parsed.issues.iter().cloned());
        let slug = parsed.slug();
        if slug.is_empty() {
            return Err(Error::invalid("skill name does not produce a usable slug"));
        }
        let now = util::now();
        let storage_path = library.store_version(&slug, &parsed.content_hash, &source_dir)?;
        let storage_string = storage_path.to_string_lossy().to_string();

        let existing = self.db.find_capability("skill", &slug)?;
        let (capability_id, version_id, created) = match &existing {
            Some(capability) => {
                let capability_id = capability.id.clone();
                if let Some(version) =
                    self.db
                        .find_version_by_hash(&capability_id, &parsed.content_hash)?
                {
                    warnings.push("This exact content is already in the library.".to_string());
                    let skill = self.build_skill(capability)?;
                    return Ok(ImportResult {
                        skill,
                        version: self.version_model(&version, &version.id),
                        created: false,
                        warnings,
                    });
                }
                warnings.push(format!(
                    "A different version of '{}' already exists; importing as a new version (nothing was overwritten).",
                    capability.slug
                ));
                let version_id = util::new_id();
                self.db.insert_version(
                    &crate::db::VersionRow {
                        id: version_id.clone(),
                        capability_id: capability_id.clone(),
                        version_label: request
                            .version_label
                            .clone()
                            .unwrap_or_else(|| parsed.version_label()),
                        content_hash: parsed.content_hash.clone(),
                        storage_path: storage_string.clone(),
                        manifest: serde_json::to_string(&parsed.manifest)?,
                        skill_md: parsed.skill_md.clone(),
                        size_bytes: parsed.size_bytes,
                        file_count: parsed.file_count,
                        notes: request.notes.clone(),
                        created_at: now.clone(),
                    },
                    capability.current_version_id.as_deref(),
                )?;
                self.db.update_capability_meta(
                    &capability_id,
                    &parsed.frontmatter.name,
                    &parsed.frontmatter.description,
                    Some(&version_id),
                    parsed.frontmatter.license.as_deref(),
                )?;
                self.db.insert_source(
                    &capability_id,
                    &source_type,
                    &uri,
                    reference.as_deref(),
                )?;
                (capability_id, version_id, true)
            }
            None => {
                let capability_id = util::new_id();
                let version_id = util::new_id();
                self.db.insert_capability(&crate::db::CapabilityRow {
                    id: capability_id.clone(),
                    kind: "skill".to_string(),
                    slug: slug.clone(),
                    name: parsed.frontmatter.name.clone(),
                    description: parsed.frontmatter.description.clone(),
                    current_version_id: Some(version_id.clone()),
                    tags: parsed.frontmatter.tags.clone(),
                    license: parsed.frontmatter.license.clone(),
                    created_at: now.clone(),
                    updated_at: now.clone(),
                })?;
                self.db.insert_version(
                    &crate::db::VersionRow {
                        id: version_id.clone(),
                        capability_id: capability_id.clone(),
                        version_label: request
                            .version_label
                            .clone()
                            .unwrap_or_else(|| parsed.version_label()),
                        content_hash: parsed.content_hash.clone(),
                        storage_path: storage_string,
                        manifest: serde_json::to_string(&parsed.manifest)?,
                        skill_md: parsed.skill_md.clone(),
                        size_bytes: parsed.size_bytes,
                        file_count: parsed.file_count,
                        notes: request.notes.clone(),
                        created_at: now.clone(),
                    },
                    None,
                )?;
                self.db.insert_source(
                    &capability_id,
                    &source_type,
                    &uri,
                    reference.as_deref(),
                )?;
                (capability_id, version_id, true)
            }
        };
        let capability = self
            .db
            .get_capability(&capability_id)?
            .ok_or_else(|| Error::not_found("imported capability is missing"))?;
        let skill = self.build_skill(&capability)?;
        let version = self
            .db
            .get_version(&version_id)?
            .ok_or_else(|| Error::not_found("imported version is missing"))?;
        let operation_id = util::new_id();
        let plan = OperationPlan {
            operation_id: operation_id.clone(),
            kind: OperationKind::Import,
            dry_run: false,
            items: Vec::new(),
            warnings: warnings.clone(),
            requires_restart_agents: Vec::new(),
            requires_confirmation: false,
            summary: PlanSummary {
                create: 0,
                replace: 0,
                remove: 0,
                noop: 0,
                conflict: 0,
                blocked: 0,
            },
            created_at: util::now(),
            plan_hash: String::new(),
            expires_at: String::new(),
            approval_state: "none".to_string(),
        };
        self.db.insert_operation(
            &operation_id,
            "import",
            false,
            &format!("Import {} {}", skill.slug, version.version_label),
            &serde_json::to_string(&plan)?,
            None,
        )?;
        let result = OperationResult {
            operation_id: operation_id.clone(),
            status: OperationStatus::Success,
            items: vec![ItemResult {
                plan_item_id: String::new(),
                agent_key: String::new(),
                target_path: version.storage_path.clone(),
                status: "success".to_string(),
                message: "Stored in the central library".to_string(),
                backup_path: None,
                installation_id: None,
            }],
            diagnostics: warnings.clone(),
            finished_at: Some(util::now()),
        };
        self.db.update_operation_status(
            &operation_id,
            "success",
            &serde_json::to_string(&result)?,
            None,
        )?;
        crate::ops::audit_log(
            &library,
            "import",
            serde_json::json!({
                "capabilityId": skill.id,
                "slug": skill.slug,
                "version": version.version_label,
                "hash": version.content_hash,
            }),
        );
        Ok(ImportResult {
            skill,
            version: self.version_model(&version, &version_id),
            created,
            warnings,
        })
    }

    /// Adopt skills found by a previous scan into the central library.
    ///
    /// Only valid, deduplicated discovered paths are imported. Read-only roots
    /// (built-in/marketplace/workspace/connector caches) are skipped unless the
    /// caller explicitly opts in, because importing hundreds of marketplace
    /// entries is rarely what the user wants.
    pub fn import_scan_skills(&self, request: ScanImportRequest) -> Result<ScanImportResult> {
        let _runtime = self.runtime_guard()?;
        self.sync_agents()?;
        let agents = self.db.list_agents()?;
        let mut candidates: Vec<(AgentRow, DiscoveredSkill)> = Vec::new();
        for agent in &agents {
            if let Some(filter) = &request.agent_ids {
                if !filter.iter().any(|id| id == &agent.id) {
                    continue;
                }
            }
            for row in self.db.list_scan_results(&agent.id)? {
                if row.status != "ok" {
                    continue;
                }
                let Ok(discovered) = serde_json::from_str::<DiscoveredSkill>(&row.payload) else {
                    continue;
                };
                if !discovered.valid {
                    continue;
                }
                if let Some(paths) = &request.paths {
                    if !paths.iter().any(|path| path == &discovered.path) {
                        continue;
                    }
                }
                candidates.push((agent.clone(), discovered));
            }
        }
        if candidates.is_empty() {
            return Err(Error::msg(
                "no matching scan results; run a scan first and select discovered skills",
            ));
        }
        let total_candidates = candidates.len();
        let max_items = request.max_items.unwrap_or(500).max(1);
        let read_only_sources = ["builtin", "marketplace", "workspace", "connector"];
        let mut seen: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        let mut result = ScanImportResult {
            imported: Vec::new(),
            imported_count: 0,
            skipped_existing: 0,
            skipped_duplicate: 0,
            skipped_read_only: 0,
            skipped_limit: 0,
            failed: Vec::new(),
            total_candidates,
            finished_at: util::now(),
        };
        for (agent, discovered) in candidates {
            let dedupe_key = (discovered.slug.clone(), discovered.content_hash.clone());
            if !seen.insert(dedupe_key) {
                result.skipped_duplicate += 1;
                continue;
            }
            if !request.include_read_only_sources
                && read_only_sources.contains(&discovered.root_source.as_str())
            {
                result.skipped_read_only += 1;
                continue;
            }
            if let Some(capability) = self.db.find_capability("skill", &discovered.slug)? {
                if self
                    .db
                    .find_version_by_hash(&capability.id, &discovered.content_hash)?
                    .is_some()
                {
                    result.skipped_existing += 1;
                    continue;
                }
            }
            if result.imported.len() + result.failed.len() >= max_items {
                result.skipped_limit += 1;
                continue;
            }
            if request.dry_run {
                result.imported.push(ScanImportedItem {
                    slug: discovered.slug.clone(),
                    name: discovered.name.clone(),
                    version_label: discovered
                        .version
                        .clone()
                        .unwrap_or_else(|| "0.0.0".to_string()),
                    agent_key: Some(agent.key.clone()),
                    path: discovered.path.clone(),
                    size_bytes: discovered.size_bytes,
                });
                continue;
            }
            match self.import_skill(ImportRequest {
                source: ImportSource::AgentDir {
                    agent_id: agent.id.clone(),
                    path: discovered.path.clone(),
                },
                skill_path: None,
                version_label: discovered.version.clone(),
                notes: Some(format!(
                    "Adopted from {} at {}",
                    agent.key, discovered.path
                )),
            }) {
                Ok(imported) => {
                    result.imported.push(ScanImportedItem {
                        slug: imported.skill.slug.clone(),
                        name: imported.skill.name.clone(),
                        version_label: imported.version.version_label.clone(),
                        agent_key: Some(agent.key.clone()),
                        path: discovered.path.clone(),
                        size_bytes: imported.version.size_bytes,
                    });
                }
                Err(err) => result.failed.push(ScanImportFailure {
                    path: discovered.path.clone(),
                    name: discovered.name.clone(),
                    error: err.to_string(),
                }),
            }
        }
        result.imported_count = result.imported.len();
        result.finished_at = util::now();
        crate::ops::audit_log(
            &self.library()?,
            "skills.adopt_scan",
            serde_json::json!({
                "totalCandidates": total_candidates,
                "imported": result.imported_count,
                "skippedExisting": result.skipped_existing,
                "skippedDuplicate": result.skipped_duplicate,
                "skippedReadOnly": result.skipped_read_only,
                "failed": result.failed.len(),
                "includeReadOnly": request.include_read_only_sources,
            }),
        );
        Ok(result)
    }

    fn resolve_skill_folder(&self, path: &Path, warnings: &mut Vec<String>) -> Result<PathBuf> {
        if !path.is_dir() {
            return Err(Error::not_found(format!(
                "directory does not exist: {}",
                path.display()
            )));
        }
        if path.join("SKILL.md").is_file() {
            return Ok(path.to_path_buf());
        }
        let candidates = skill::find_skill_dirs(path);
        if candidates.len() == 1 {
            return Ok(candidates[0].clone());
        }
        if candidates.is_empty() {
            return Err(Error::invalid(format!(
                "no skill directory with SKILL.md found under {}",
                path.display()
            )));
        }
        warnings.push(format!(
            "{} contains {} skills; import them one at a time.",
            path.display(),
            candidates.len()
        ));
        Err(Error::conflict(format!(
            "directory contains {} skill candidates; pass a specific skill path",
            candidates.len()
        )))
    }

    fn pick_candidate(
        &self,
        candidates: Vec<PathBuf>,
        skill_path: Option<&str>,
        root: &Path,
    ) -> Result<PathBuf> {
        if let Some(relative) = skill_path {
            let candidate = root.join(relative);
            if candidate.join("SKILL.md").is_file() {
                return Ok(candidate);
            }
            return Err(Error::not_found(format!(
                "{} does not contain a SKILL.md",
                candidate.display()
            )));
        }
        match candidates.len() {
            0 => Err(Error::invalid(
                "no skill directory with SKILL.md found in the imported source",
            )),
            1 => Ok(candidates[0].clone()),
            _ => {
                let listing: Vec<String> = candidates
                    .iter()
                    .take(10)
                    .map(|path| {
                        path.strip_prefix(root)
                            .unwrap_or(path)
                            .to_string_lossy()
                            .to_string()
                    })
                    .collect();
                Err(Error::conflict(format!(
                    "source contains {} skills; specify which one to import: {}",
                    candidates.len(),
                    listing.join(", ")
                )))
            }
        }
    }

    // -- distribution ------------------------------------------------------

    pub fn plan_install(&self, request: InstallRequest) -> Result<OperationPlan> {
        let capability = self
            .db
            .get_capability(&request.capability_id)?
            .ok_or_else(|| Error::not_found("skill does not exist"))?;
        if capability.kind != "skill" {
            return Err(Error::unsupported("only skills can be distributed in this build"));
        }
        let version_id = request
            .version_id
            .clone()
            .or_else(|| capability.current_version_id.clone())
            .ok_or_else(|| Error::msg("skill has no version to install"))?;
        let version = self
            .db
            .get_version(&version_id)?
            .ok_or_else(|| Error::not_found("version does not exist"))?;
        if version.capability_id != capability.id {
            return Err(Error::msg("version does not belong to the skill"));
        }
        if !Path::new(&version.storage_path).is_dir() {
            return Err(Error::Verification(format!(
                "library copy is missing: {}",
                version.storage_path
            )));
        }
        let strategy = request.strategy.unwrap_or_else(|| {
            self.settings()
                .map(|settings| settings.default_strategy)
                .unwrap_or(InstallStrategy::Copy)
        });
        let home = self.config.home.clone();
        let mut items = Vec::new();
        let mut warnings = Vec::new();
        let mut restarts: Vec<String> = Vec::new();

        for agent_id in &request.agent_ids {
            let Some(agent_row) = self.db.get_agent(agent_id)? else {
                warnings.push(format!("Unknown agent id {agent_id} was skipped."));
                continue;
            };
            let adapter = find_adapter(&agent_row.adapter_id)
                .or_else(|| find_adapter(&agent_row.key))
                .ok_or_else(|| Error::msg("unknown adapter"))?;
            let detection = adapter.detect(&home);
            let mut item_warnings = Vec::new();
            let (root, scope) = match self.pick_install_root(adapter.as_ref(), &agent_row.to_model()) {
                Some(root) => root,
                None => {
                    items.push(self.blocked_item(
                        &capability,
                        &version,
                        agent_row.id.clone(),
                        agent_row.key.clone(),
                        agent_row.name.clone(),
                        format!(
                            "{} has no writable global skill root in AgentHub yet. Add a project skill root on the Agents page first.",
                            agent_row.name
                        ),
                    ));
                    continue;
                }
            };
            let mut chosen_strategy = strategy;
            if chosen_strategy == InstallStrategy::Symlink {
                match adapter.symlink_support() {
                    SymlinkSupport::Unsupported => {
                        chosen_strategy = InstallStrategy::Copy;
                        item_warnings.push(
                            "This agent does not support symlinked skills; copying instead."
                                .to_string(),
                        );
                    }
                    SymlinkSupport::Unverified => item_warnings.push(
                        "Symlink support for this agent is unverified; the link will be created and verified, but agent discovery should be checked manually."
                            .to_string(),
                    ),
                    SymlinkSupport::Supported => {}
                }
            }
            if detection.status != AgentStatus::Installed
                && detection.status != AgentStatus::VerificationRequired
            {
                items.push(self.blocked_item(
                    &capability,
                    &version,
                    agent_row.id.clone(),
                    agent_row.key.clone(),
                    agent_row.name.clone(),
                    format!("{} is not installed on this Mac.", agent_row.name),
                ));
                continue;
            }
            if let Some(note) = adapter.requires_restart_note() {
                restarts.push(format!("{}: {}", agent_row.name, note));
            }
            let target = root.join(&capability.slug);
            let previous = self
                .db
                .find_installation(&agent_row.id, &target.to_string_lossy())?;
            let current = current_target_hash(&target);
            let (action, diff) = if current.is_none() {
                (PlanAction::Create, None)
            } else {
                let recorded = previous
                    .as_ref()
                    .and_then(|row| row.content_hash.clone());
                let desired = Some(version.content_hash.clone());
                match &recorded {
                    Some(recorded_hash) if current.as_deref() == Some(recorded_hash.as_str()) => {
                        if current == desired {
                            (PlanAction::Noop, None)
                        } else {
                            (
                                PlanAction::Replace,
                                Some(format!(
                                    "Replace version {} with {}",
                                    previous
                                        .as_ref()
                                        .and_then(|row| row.version_id.clone())
                                        .unwrap_or_default(),
                                    version.version_label
                                )),
                            )
                        }
                    }
                    Some(_) => (
                        PlanAction::Conflict,
                        Some(
                            "The deployed copy was modified outside AgentHub (content hash drifted)."
                                .to_string(),
                        ),
                    ),
                    None => {
                        if current == desired {
                            (
                                PlanAction::Noop,
                                Some(
                                    "Existing identical skill directory is not tracked yet; AgentHub will adopt it."
                                        .to_string(),
                                ),
                            )
                        } else {
                            (
                                PlanAction::Conflict,
                                Some(
                                    "A different skill with the same directory name already exists and is not managed by AgentHub."
                                        .to_string(),
                                ),
                            )
                        }
                    }
                }
            };
            items.push(PlanItem {
                id: util::new_id(),
                capability_id: Some(capability.id.clone()),
                capability_name: capability.name.clone(),
                version_id: Some(version.id.clone()),
                version_label: Some(version.version_label.clone()),
                agent_id: agent_row.id.clone(),
                agent_key: agent_row.key.clone(),
                agent_name: agent_row.name.clone(),
                install_kind: "skill_dir".to_string(),
                action,
                strategy: chosen_strategy,
                target_path: target.to_string_lossy().to_string(),
                source_path: Some(version.storage_path.clone()),
                current_hash: current,
                desired_hash: Some(version.content_hash.clone()),
                config_key: None,
                scope,
                target_format: None,
                payload: None,
                warnings: item_warnings,
                requires_restart: adapter.requires_restart_note().is_some(),
                diff,
                previous_installation: previous
                    .as_ref()
                    .map(serde_json::to_value)
                    .transpose()?,
            });
            let _ = scope;
        }

        // When this is an update, surface version-to-version impact (scripts,
        // network, dependencies, affected deployments) in the plan itself.
        let from_version_id = items
            .iter()
            .filter_map(|item| item.previous_installation.as_ref())
            .filter_map(|value| {
                serde_json::from_value::<InstallationRow>(value.clone())
                    .ok()
                    .and_then(|row| row.version_id)
            })
            .find(|version_id| version_id != &version.id);
        if let Some(from_version_id) = from_version_id {
            match self.preview_update(ImpactRequest {
                capability_id: capability.id.clone(),
                from_version_id: Some(from_version_id),
                to_version_id: version.id.clone(),
            }) {
                Ok(impact) => {
                    warnings.push(format!(
                        "Update impact: {} (risk {}, {} affected installation(s), revalidation required: {}).",
                        impact.summary,
                        impact.risk,
                        impact.affected_installation_count,
                        impact.requires_revalidation
                    ));
                    if impact.requires_revalidation {
                        warnings.push(
                            "This update changes scripts, SKILL.md, dependencies or network access. Re-record validation evidence after applying it."
                                .to_string(),
                        );
                    }
                }
                Err(err) => warnings.push(format!(
                    "Could not compute update impact automatically: {err}"
                )),
            }
        }
        let plan = self.persist_plan(
            OperationKind::Install,
            format!("Install {} to {} agent(s)", capability.name, request.agent_ids.len()),
            items,
            warnings,
            restarts,
            request.force,
        )?;
        Ok(plan)
    }

    fn pick_install_root(
        &self,
        adapter: &dyn AgentAdapter,
        record: &AgentRecord,
    ) -> Option<(PathBuf, Scope)> {
        for custom in &record.custom_skill_roots {
            let path = PathBuf::from(custom);
            if path.is_dir() || writable_ancestor(&path) {
                return Some((path, Scope::Custom));
            }
        }
        for path in adapter.install_roots(&self.config.home) {
            if path.is_dir() || writable_ancestor(&path) {
                return Some((path, Scope::Global));
            }
        }
        None
    }

    fn blocked_item(
        &self,
        capability: &crate::db::CapabilityRow,
        version: &crate::db::VersionRow,
        agent_id: String,
        agent_key: String,
        agent_name: String,
        reason: String,
    ) -> PlanItem {
        PlanItem {
            id: util::new_id(),
            capability_id: Some(capability.id.clone()),
            capability_name: capability.name.clone(),
            version_id: Some(version.id.clone()),
            version_label: Some(version.version_label.clone()),
            agent_id,
            agent_key,
            agent_name,
            install_kind: "skill_dir".to_string(),
            action: PlanAction::Blocked,
            strategy: InstallStrategy::Copy,
            target_path: String::new(),
            source_path: Some(version.storage_path.clone()),
            current_hash: None,
            desired_hash: Some(version.content_hash.clone()),
            config_key: None,
            scope: Scope::Global,
            target_format: None,
            payload: None,
            warnings: vec![reason],
            requires_restart: false,
            diff: None,
            previous_installation: None,
        }
    }

    pub fn plan_uninstall(&self, request: UninstallRequest) -> Result<OperationPlan> {
        let mut items = Vec::new();
        let mut warnings = Vec::new();
        for installation_id in &request.installation_ids {
            let Some(row) = self.db.get_installation(installation_id)? else {
                warnings.push(format!("Installation {installation_id} no longer exists."));
                continue;
            };
            if row.kind != "skill" {
                warnings.push(format!(
                    "Installation {installation_id} is a {} item; remove it from the MCP page instead.",
                    row.kind
                ));
                continue;
            }
            let (Some(capability_id), Some(version_id)) = (&row.capability_id, &row.version_id) else {
                warnings.push(format!("Installation {installation_id} has no capability link."));
                continue;
            };
            let capability = self
                .db
                .get_capability(capability_id)?
                .ok_or_else(|| Error::not_found("capability is missing"))?;
            let agent = self
                .db
                .get_agent(&row.agent_id)?
                .ok_or_else(|| Error::not_found("agent is missing"))?;
            let version = self.db.get_version(version_id)?;
            items.push(PlanItem {
                id: util::new_id(),
                capability_id: Some(capability_id.clone()),
                capability_name: capability.name.clone(),
                version_id: Some(version_id.clone()),
                version_label: version.as_ref().map(|v| v.version_label.clone()),
                agent_id: row.agent_id.clone(),
                agent_key: agent.key.clone(),
                agent_name: agent.name.clone(),
                install_kind: "skill_dir".to_string(),
                action: PlanAction::Remove,
                strategy: InstallStrategy::parse(&row.strategy),
                target_path: row.target_path.clone(),
                source_path: row.source_path.clone(),
                current_hash: current_target_hash(Path::new(&row.target_path)),
                desired_hash: row.content_hash.clone(),
                config_key: Some(row.config_key.clone()),
                scope: Scope::parse(&row.scope),
                target_format: None,
                payload: None,
                warnings: Vec::new(),
                requires_restart: false,
                diff: Some("Remove the deployed skill directory; a snapshot is kept for rollback.".to_string()),
                previous_installation: Some(serde_json::to_value(&row)?),
            });
        }
        if items.is_empty() {
            return Err(Error::not_found("no matching installations to remove"));
        }
        self.persist_plan(
            OperationKind::Uninstall,
            format!("Remove {} installation(s)", items.len()),
            items,
            warnings,
            Vec::new(),
            request.force,
        )
    }

    fn persist_plan(
        &self,
        kind: OperationKind,
        summary: String,
        items: Vec<PlanItem>,
        warnings: Vec<String>,
        restarts: Vec<String>,
        force: bool,
    ) -> Result<OperationPlan> {
        let _runtime = self.runtime_guard()?;
        let operation_id = util::new_id();
        let summary_counts = plan_summary(&items);
        let plan_created_at = util::now();
        let plan_expires_at = approval_expiry_from_now(APPROVAL_TTL_MINUTES);
        let plan_hash = plan_digest(&kind, &items);
        let plan = OperationPlan {
            operation_id: operation_id.clone(),
            kind,
            dry_run: true,
            items,
            warnings,
            requires_restart_agents: restarts,
            requires_confirmation: summary_counts.conflict > 0 || force,
            summary: summary_counts,
            created_at: plan_created_at,
            plan_hash: plan_hash.clone(),
            expires_at: plan_expires_at.clone(),
            approval_state: "none".to_string(),
        };
        self.db.insert_operation(
            &operation_id,
            kind.as_str(),
            true,
            &summary,
            &serde_json::to_string(&plan)?,
            None,
        )?;
        self.db
            .set_operation_plan_meta(&operation_id, &plan_hash, &plan_expires_at)?;
        Ok(plan)
    }

    pub fn get_operation(&self, operation_id: &str) -> Result<OperationView> {
        let row = self
            .db
            .get_operation(operation_id)?
            .ok_or_else(|| Error::not_found("operation does not exist"))?;
        self.operation_view(&row)
    }

    pub fn list_operations(&self, limit: usize) -> Result<Vec<OperationView>> {
        let rows = self.db.list_operations(limit)?;
        let mut out = Vec::new();
        for row in &rows {
            out.push(self.operation_view(row)?);
        }
        Ok(out)
    }

    fn operation_view(&self, row: &crate::db::OperationRow) -> Result<OperationView> {
        let plan: Option<OperationPlan> = serde_json::from_str(&row.plan).ok();
        let result: Option<OperationResult> = serde_json::from_str(&row.result)
            .ok()
            .filter(|result: &OperationResult| !result.items.is_empty() || result.status != OperationStatus::Planned);
        let status = OperationStatus::parse(&row.status);
        let has_items = plan
            .as_ref()
            .map(|plan| !plan.items.is_empty())
            .unwrap_or(false);
        let already_rolled_back = self
            .db
            .list_operations(200)?
            .into_iter()
            .any(|op| {
                op.rollback_of.as_deref() == Some(row.id.as_str())
                    && matches!(
                        OperationStatus::parse(&op.status),
                        OperationStatus::Success
                            | OperationStatus::Partial
                            | OperationStatus::Running
                    )
            });
        let approval_state = if row.approval_state == "approved"
            && row
                .approval_expires_at
                .as_deref()
                .map(crate::ops::approval_is_expired)
                .unwrap_or(false)
        {
            "expired".to_string()
        } else {
            row.approval_state.clone()
        };
        let steps = self.db.list_operation_steps(&row.id)?;
        Ok(OperationView {
            id: row.id.clone(),
            kind: OperationKind::parse(&row.kind),
            status,
            dry_run: row.dry_run,
            actor: row.actor.clone(),
            summary: row.summary.clone(),
            error: row.error.clone(),
            rollback_of: row.rollback_of.clone(),
            started_at: row.started_at.clone(),
            finished_at: row.finished_at.clone(),
            item_count: plan.as_ref().map(|plan| plan.items.len()).unwrap_or(0),
            can_rollback: has_items
                && !already_rolled_back
                && matches!(status, OperationStatus::Success | OperationStatus::Partial)
                && !matches!(
                    OperationKind::parse(&row.kind),
                    OperationKind::Rollback
                        | OperationKind::Backup
                        | OperationKind::Import
                        | OperationKind::Scan
                ),
            plan_hash: row.plan_hash.clone(),
            expires_at: row.approval_expires_at.clone(),
            approval_state,
            approved_at: row.approved_at.clone(),
            approved_by: row.approved_by.clone(),
            recovery_state: row.recovery_state.clone(),
            steps,
            plan,
            result,
        })
    }

    /// Read-only preview of the approval state, plan hash and journal.
    pub fn preview_operation(&self, operation_id: &str) -> Result<OperationView> {
        self.get_operation(operation_id)
    }

    /// Whitelist assertion for every non-blocked plan target.
    ///
    /// `ops::preflight` validates path shape and CAS hashes, but a persisted
    /// plan could still name a path outside the agent roots AgentHub is
    /// allowed to manage. Before issuing an approval or starting an apply,
    /// require each target to fall under the selected adapter's install/MCP
    /// roots, a user-configured custom skill root, or an installation that
    /// AgentHub already recorded for that agent.
    fn validate_plan_targets(&self, plan: &OperationPlan) -> Result<()> {
        if plan.items.is_empty() {
            return Ok(());
        }
        let home = &self.config.home;
        let project_roots = self.project_roots()?;
        let agents = self.db.list_agents()?;
        for item in &plan.items {
            if item.action == PlanAction::Blocked || item.target_path.is_empty() {
                continue;
            }
            let target = PathBuf::from(&item.target_path);
            if !target.is_absolute() {
                return Err(Error::blocked(format!(
                    "plan target must be an absolute path: {}",
                    item.target_path
                )));
            }
            let normalized_target = util::normalize(&target);
            let agent = agents
                .iter()
                .find(|row| row.id == item.agent_id || row.key == item.agent_key)
                .ok_or_else(|| {
                    Error::blocked(format!(
                        "plan item for {} references unknown agent '{}'",
                        item.capability_name, item.agent_key
                    ))
                })?;
            let adapter = find_adapter(&agent.adapter_id)
                .or_else(|| find_adapter(&agent.key))
                .ok_or_else(|| {
                    Error::blocked(format!("unknown adapter for agent '{}'", agent.key))
                })?;
            let record = agent.to_model();
            let mut allowed: Vec<PathBuf> = Vec::new();
            match item.install_kind.as_str() {
                "skill_dir" => {
                    allowed.extend(adapter.install_roots(home));
                    for root in &record.custom_skill_roots {
                        allowed.push(PathBuf::from(root));
                    }
                    if matches!(item.action, PlanAction::Remove | PlanAction::Noop)
                        && self
                            .db
                            .find_installation(&item.agent_id, &item.target_path)?
                            .is_some()
                    {
                        // Removing (or adopting) an installation AgentHub itself recorded.
                        allowed.push(normalized_target.clone());
                    }
                }
                "mcp_config" => {
                    for spec in adapter.resolved_mcp_targets(home) {
                        allowed.push(spec.path);
                    }
                    for project in &project_roots {
                        for spec in adapter.project_mcp_target_specs(project) {
                            allowed.push(spec.path);
                        }
                    }
                    if matches!(item.action, PlanAction::Remove | PlanAction::Replace)
                        && item
                            .config_key
                            .as_deref()
                            .map(|key| {
                                self.db
                                    .find_mcp_installation(&item.agent_id, &item.target_path, key)
                                    .map(|row| row.is_some())
                            })
                            .transpose()?
                            .unwrap_or(false)
                    {
                        allowed.push(normalized_target.clone());
                    }
                }
                other => {
                    return Err(Error::blocked(format!(
                        "unsupported plan item kind '{other}'"
                    )));
                }
            }
            let within = allowed.iter().any(|root| {
                let root = util::normalize(root);
                normalized_target == root
                    || (item.install_kind == "skill_dir"
                        && normalized_target.starts_with(&root))
            });
            if !within {
                return Err(Error::blocked(format!(
                    "refusing plan target outside the agent's allowed roots: {}",
                    item.target_path
                )));
            }
        }
        Ok(())
    }

    /// Issue a one-time approval token bound to `expected_plan_hash`.
    ///
    /// The token itself is returned to the caller exactly once; the database
    /// stores only its SHA-256. A changed plan or an expired deadline forces a
    /// new approval.
    pub fn approve_operation(
        &self,
        operation_id: &str,
        expected_plan_hash: &str,
    ) -> Result<ApprovalGrant> {
        self.approve_operation_as(CallerRole::Local, operation_id, expected_plan_hash)
    }

    /// Issue an approval token as a specific caller surface. Only local
    /// trusted surfaces (`Local` / `Cli` / `Gui`) may approve; `Mcp` and
    /// `Remote` callers are refused before any state is touched.
    pub fn approve_operation_as(
        &self,
        caller: CallerRole,
        operation_id: &str,
        expected_plan_hash: &str,
    ) -> Result<ApprovalGrant> {
        if !caller.is_trusted_local() {
            return Err(Error::blocked(format!(
                "caller role '{}' cannot approve operations; approval requires a local trusted surface (cli/gui)",
                caller.as_str()
            )));
        }
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let row = self
            .db
            .get_operation(operation_id)?
            .ok_or_else(|| Error::not_found("operation does not exist"))?;
        let status = OperationStatus::parse(&row.status);
        if status != OperationStatus::Planned {
            return Err(Error::conflict(format!(
                "operation is in state '{}' and cannot be approved",
                row.status
            )));
        }
        let plan: OperationPlan = serde_json::from_str(&row.plan)
            .map_err(|err| Error::msg(format!("operation plan is unreadable: {err}")))?;
        let current_hash = plan_digest(&plan.kind, &plan.items);
        let stored_hash = row
            .plan_hash
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| current_hash.clone());
        if expected_plan_hash != stored_hash || stored_hash != current_hash {
            return Err(Error::ExternalModification(
                "plan hash changed; re-preview the operation and approve again".to_string(),
            ));
        }
        self.validate_plan_targets(&plan)?;
        let expires_at = approval_expiry_from_now(APPROVAL_TTL_MINUTES);
        let token = crate::ops::new_approval_token();
        let token_hash = crate::ops::approval_token_hash(&token);
        let approved_at = util::now();
        let approved_by = caller.actor_label();
        self.db.set_operation_approval(
            operation_id,
            &token_hash,
            approved_by,
            &approved_at,
            &expires_at,
        )?;
        self.db.insert_audit_event(
            approved_by,
            "operation.approved",
            Some(operation_id),
            &serde_json::json!({
                "planHash": stored_hash,
                "expiresAt": expires_at,
                "callerRole": caller.as_str(),
                "approvedBy": approved_by,
            }),
        )?;
        Ok(ApprovalGrant {
            operation_id: operation_id.to_string(),
            plan_hash: stored_hash,
            approval_token: token,
            approved_at,
            expires_at,
            caller_role: caller,
        })
    }

    /// Apply an approved operation. Verifies the bearer token, deadline, plan
    /// hash and (in the executor) the on-disk CAS hashes before writing.
    pub fn apply_operation_approved(
        &self,
        operation_id: &str,
        approval_token: &str,
        idempotency_key: Option<&str>,
    ) -> Result<OperationResult> {
        self.apply_operation_approved_as(
            CallerRole::Local,
            operation_id,
            approval_token,
            idempotency_key,
        )
    }

    /// Apply an approved operation as a specific caller surface. Non-local
    /// roles are refused before any lock, state read or write happens.
    pub fn apply_operation_approved_as(
        &self,
        caller: CallerRole,
        operation_id: &str,
        approval_token: &str,
        idempotency_key: Option<&str>,
    ) -> Result<OperationResult> {
        if !caller.is_trusted_local() {
            return Err(Error::blocked(format!(
                "caller role '{}' cannot apply operations; apply requires a local trusted surface (cli/gui)",
                caller.as_str()
            )));
        }
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime =
            crate::runtime::acquire(&self.config.data_dir, crate::runtime::RuntimeKind::detect())?;
        self.apply_operation_approved_locked(caller, operation_id, approval_token, idempotency_key, false)
    }

    fn apply_operation_approved_locked(
        &self,
        caller: CallerRole,
        operation_id: &str,
        approval_token: &str,
        idempotency_key: Option<&str>,
        force: bool,
    ) -> Result<OperationResult> {
        let row = self
            .db
            .get_operation(operation_id)?
            .ok_or_else(|| Error::not_found("operation does not exist"))?;
        let status = OperationStatus::parse(&row.status);
        if let Some(key) = idempotency_key {
            if let Some(existing) = self.db.find_operation_by_idempotency(key)? {
                if existing.id == operation_id {
                    let result: OperationResult = serde_json::from_str(&existing.result)
                        .map_err(|err| Error::msg(format!("stored result is unreadable: {err}")))?;
                    if matches!(
                        result.status,
                        OperationStatus::Success | OperationStatus::Partial
                    ) {
                        return Ok(result);
                    }
                } else {
                    return Err(Error::conflict(
                        "idempotency key is already used by another operation",
                    ));
                }
            }
        }
        if !matches!(
            status,
            OperationStatus::Planned | OperationStatus::Running
        ) {
            return Err(Error::conflict(format!(
                "operation is in state '{}' and cannot be applied",
                row.status
            )));
        }
        let plan: OperationPlan = serde_json::from_str(&row.plan)
            .map_err(|err| Error::msg(format!("operation plan is unreadable: {err}")))?;
        let current_hash = plan_digest(&plan.kind, &plan.items);
        if row.plan_hash.as_deref().unwrap_or("") != current_hash {
            return Err(Error::ExternalModification(
                "plan content changed since it was persisted; re-preview required".to_string(),
            ));
        }
        self.validate_plan_targets(&plan)?;
        let stored_token_hash = row.approval_token_hash.as_deref().unwrap_or("");
        if stored_token_hash.is_empty() {
            return Err(Error::conflict(
                "operation has no approval; call operations_approve first",
            ));
        }
        let presented = crate::ops::approval_token_hash(approval_token);
        if !constant_time_eq(stored_token_hash.as_bytes(), presented.as_bytes()) {
            return Err(Error::Blocked(
                "approval token does not match this operation".to_string(),
            ));
        }
        let expires_at = row.approval_expires_at.as_deref().unwrap_or("");
        if crate::ops::approval_is_expired(expires_at) {
            return Err(Error::conflict(
                "approval expired; request a new approval token",
            ));
        }
        self.db.set_operation_state(
            operation_id,
            "running",
            None,
            idempotency_key,
        )?;
        self.db.insert_audit_event(
            caller.actor_label(),
            "operation.apply",
            Some(operation_id),
            &serde_json::json!({
                "planHash": current_hash,
                "callerRole": caller.as_str(),
            }),
        )?;
        let executor = Executor {
            db: &self.db,
            library: &self.library()?,
        };
        executor.apply(&plan, force)
    }

    /// Legacy/trusted entry point used by the existing CLI `--yes` flow and by
    /// tests. It still records an explicit approval bound to the plan hash so
    /// every external write remains auditable; new callers should use
    /// `approve_operation` + `apply_operation_approved`.
    pub fn apply_operation(&self, operation_id: &str, force: bool) -> Result<OperationResult> {
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime =
            crate::runtime::acquire(&self.config.data_dir, crate::runtime::RuntimeKind::detect())?;
        let row = self
            .db
            .get_operation(operation_id)?
            .ok_or_else(|| Error::not_found("operation does not exist"))?;
        let status = OperationStatus::parse(&row.status);
        if status != OperationStatus::Planned {
            return Err(Error::conflict(format!(
                "operation is in state '{}' and cannot be applied again",
                row.status
            )));
        }
        let plan: OperationPlan = serde_json::from_str(&row.plan)?;
        let plan_hash = plan_digest(&plan.kind, &plan.items);
        let token = crate::ops::new_approval_token();
        let expires_at = approval_expiry_from_now(APPROVAL_TTL_MINUTES);
        self.db.set_operation_approval(
            operation_id,
            &crate::ops::approval_token_hash(&token),
            if force { "local-user(force)" } else { "local-user(yes)" },
            &util::now(),
            &expires_at,
        )?;
        self.db
            .set_operation_plan_meta(operation_id, &plan_hash, &expires_at)?;
        self.db.insert_audit_event(
            "local-user",
            "operation.auto_approved",
            Some(operation_id),
            &serde_json::json!({ "planHash": plan_hash, "force": force }),
        )?;
        self.apply_operation_approved_locked(CallerRole::Local, operation_id, &token, None, force)
    }

    pub fn rollback_operation(&self, operation_id: &str) -> Result<OperationResult> {
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime =
            crate::runtime::acquire(&self.config.data_dir, crate::runtime::RuntimeKind::detect())?;
        let executor = Executor {
            db: &self.db,
            library: &self.library()?,
        };
        executor.rollback(operation_id)
    }

    pub fn list_snapshots(&self, operation_id: &str) -> Result<Vec<SnapshotView>> {
        Executor {
            db: &self.db,
            library: &self.library()?,
        }
        .list_snapshots(operation_id)
    }

    pub fn list_snapshots_all(&self, limit: usize) -> Result<Vec<SnapshotView>> {
        Ok(self
            .db
            .list_all_snapshots(limit)?
            .into_iter()
            .map(|row| SnapshotView {
                id: row.id,
                operation_id: row.operation_id,
                kind: row.kind,
                original_path: row.original_path,
                backup_path: row.backup_path,
                existed: row.existed,
                hash_before: row.hash_before,
                created_at: row.created_at,
            })
            .collect())
    }

    pub fn create_backup(&self) -> Result<BackupResult> {
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime =
            crate::runtime::acquire(&self.config.data_dir, crate::runtime::RuntimeKind::detect())?;
        self.library()?.create_backup(&self.db, APP_VERSION)
    }

    pub fn list_backups(&self) -> Result<Vec<BackupView>> {
        self.library()?.list_backups()
    }

    /// Restore the metadata database from a validated backup.
    ///
    /// Safety sequence:
    /// 1. validate the backup id/path, manifest and (when present) SHA-256;
    /// 2. open the backup read-only and run `integrity_check` before touching
    ///    the live database;
    /// 3. create a fresh safety backup of the current state;
    /// 4. atomically replace the DB file (dropping the live connection first)
    ///    and remove stale WAL/SHM files;
    /// 5. verify the restored database; on any failure restore the safety copy
    ///    and return an error.
    pub fn restore_backup(&mut self, backup_id: &str) -> Result<RestoreResult> {
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime =
            crate::runtime::acquire(&self.config.data_dir, crate::runtime::RuntimeKind::detect())?;
        if !backup_id.starts_with("backup-")
            || backup_id.contains('/')
            || backup_id.contains('\\')
            || backup_id.contains("..")
        {
            return Err(Error::invalid("invalid backup id"));
        }
        let library = self.library()?;
        let backup_dir = library.backups_dir().join(backup_id);
        let source_db = backup_dir.join("agenthub.db");
        if !source_db.is_file() {
            return Err(Error::not_found(format!(
                "backup {backup_id} does not exist"
            )));
        }
        let manifest_text = fs::read_to_string(backup_dir.join("manifest.json"))
            .map_err(|err| Error::msg(format!("backup manifest is unreadable: {err}")))?;
        let manifest: library::BackupManifest = serde_json::from_str(&manifest_text)
            .map_err(|err| Error::msg(format!("backup manifest is invalid: {err}")))?;
        if manifest.id != backup_id {
            return Err(Error::conflict("backup manifest id does not match its directory"));
        }
        if let Some(expected) = &manifest.database_sha256 {
            let actual = util::hash_file(&source_db)?;
            if &actual != expected {
                return Err(Error::Verification(
                    "backup checksum mismatch; refusing to restore".to_string(),
                ));
            }
        }
        {
            let probe = crate::db::Database::open(&source_db)?;
            let report = probe.integrity_check()?;
            drop(probe);
            if !report.ok {
                return Err(Error::Verification(format!(
                    "backup integrity check failed: {}",
                    report.details.join("; ")
                )));
            }
        }

        let safety = library.create_backup(&self.db, APP_VERSION)?;
        let db_path = self.config.db_path.clone();
        let safety_db = PathBuf::from(&safety.path).join("agenthub.db");
        let temporary = db_path.with_file_name(format!(".agenthub-restore-{}.db", util::new_id()));

        // Close the live connection before replacing the file.
        let old = std::mem::replace(&mut self.db, crate::db::Database::open_in_memory()?);
        drop(old);
        remove_sqlite_sidecars(&db_path);

        if let Err(err) = fs::copy(&source_db, &temporary) {
            self.db = crate::db::Database::open(&db_path)?;
            return Err(Error::msg(format!("cannot stage restored database: {err}")));
        }
        if let Err(err) = fs::rename(&temporary, &db_path) {
            let _ = fs::remove_file(&temporary);
            self.db = crate::db::Database::open(&db_path)?;
            return Err(Error::msg(format!("cannot replace database: {err}")));
        }

        let restored = match crate::db::Database::open(&db_path) {
            Ok(db) => {
                self.db = db;
                match self.db.integrity_check() {
                    Ok(report) if report.ok => Some(report),
                    Ok(report) => {
                        let _ = report;
                        None
                    }
                    Err(_) => None,
                }
            }
            Err(_) => None,
        };
        let Some(report) = restored else {
            // Roll back to the safety copy and reopen it.
            remove_sqlite_sidecars(&db_path);
            let _ = fs::copy(&safety_db, &db_path);
            self.db = crate::db::Database::open(&db_path)?;
            return Err(Error::Verification(format!(
                "restored database failed validation; previous state kept in safety backup {}",
                safety.id
            )));
        };
        let capability_count = self.db.count_capabilities("skill")?;
        Ok(RestoreResult {
            backup_id: backup_id.to_string(),
            restored_at: util::now(),
            safety_backup_id: safety.id,
            schema_version: report.schema_version,
            integrity_ok: report.ok,
            capability_count,
        })
    }

    // -- change detection --------------------------------------------------

    pub fn check_changes(&self) -> Result<ChangeCheck> {
        let mut drifted = Vec::new();
        let mut missing = Vec::new();
        let mut warnings = Vec::new();
        for row in self.db.list_installations()? {
            if row.kind != "skill" {
                continue;
            }
            let path = Path::new(&row.target_path);
            let current = current_target_hash(path);
            let view = self.installation_view(&row)?;
            if fs::symlink_metadata(path).is_err() {
                missing.push(view);
                continue;
            }
            match (&current, &row.content_hash) {
                (Some(current), Some(recorded)) if current != recorded => {
                    drifted.push(view);
                }
                (Some(_), None) => drifted.push(view),
                _ => {}
            }
        }
        if !drifted.is_empty() {
            warnings.push(format!(
                "{} deployed skill(s) were modified outside AgentHub.",
                drifted.len()
            ));
        }
        if !missing.is_empty() {
            warnings.push(format!(
                "{} tracked skill(s) are missing from disk.",
                missing.len()
            ));
        }
        let updates: Vec<Skill> = self
            .list_skills()?
            .into_iter()
            .filter(|skill| skill.update_available)
            .collect();
        Ok(ChangeCheck {
            checked_at: util::now(),
            drifted,
            missing,
            updates,
            warnings,
        })
    }

    // -- dashboard / doctor ------------------------------------------------

    pub fn dashboard(&self) -> Result<Dashboard> {
        let agents = self.list_agents()?;
        let skills = self.list_skills()?;
        let installations: Vec<InstallationRow> = self
            .db
            .list_installations()?
            .into_iter()
            .filter(|row| row.kind == "skill")
            .collect();
        let changes = self.check_changes()?;
        let recent_operations = self.list_operations(8)?;
        let mut issues = Vec::new();
        for agent in &agents {
            if agent.status == AgentStatus::VerificationRequired {
                issues.push(Issue {
                    severity: "warning".to_string(),
                    kind: "agent_verification".to_string(),
                    title: format!("{} needs verification", agent.name),
                    detail: agent.notes.join(" "),
                    agent_key: Some(agent.key.clone()),
                    capability_id: None,
                });
            }
            if agent.status == AgentStatus::Installed
                && agent.skill_roots.iter().all(|root| !root.exists)
            {
                issues.push(Issue {
                    severity: "info".to_string(),
                    kind: "missing_skill_root".to_string(),
                    title: format!("{} has no visible skill root yet", agent.name),
                    detail: "Add a project folder on the Agents page so AgentHub can discover and deploy skills."
                        .to_string(),
                    agent_key: Some(agent.key.clone()),
                    capability_id: None,
                });
            }
        }
        for installation in &changes.drifted {
            issues.push(Issue {
                severity: "warning".to_string(),
                kind: "drift".to_string(),
                title: format!("{} was modified outside AgentHub", installation.agent_name),
                detail: installation.target_path.to_string(),
                agent_key: Some(installation.agent_key.clone()),
                capability_id: Some(installation.capability_id.clone()),
            });
        }
        for installation in &changes.missing {
            issues.push(Issue {
                severity: "error".to_string(),
                kind: "missing".to_string(),
                title: format!("{} is missing on {}", installation.target_path, installation.agent_name),
                detail: "The tracked installation no longer exists on disk.".to_string(),
                agent_key: Some(installation.agent_key.clone()),
                capability_id: Some(installation.capability_id.clone()),
            });
        }
        let pending_updates = changes.updates.len();
        let mcp_servers = self.db.list_mcp()?.len();
        let plugins = self.db.list_plugins()?.len();
        Ok(Dashboard {
            stats: DashboardStats {
                agents_detected: agents
                    .iter()
                    .filter(|agent| {
                        matches!(
                            agent.status,
                            AgentStatus::Installed | AgentStatus::VerificationRequired
                        )
                    })
                    .count(),
                agents_total: agents.len(),
                skills: skills.len(),
                mcp_servers,
                plugins,
                installations: installations.len(),
                pending_updates,
                conflicts: changes.drifted.len(),
                warnings: issues.iter().filter(|issue| issue.severity != "info").count(),
            },
            agents: agents
                .iter()
                .map(|agent| AgentSummary {
                    id: agent.id.clone(),
                    key: agent.key.clone(),
                    name: agent.name.clone(),
                    vendor: agent.vendor.clone(),
                    status: agent.status,
                    skill_count: agent.skill_count,
                    installed_skill_count: agent.installed_skill_count,
                })
                .collect(),
            recent_operations,
            issues,
            library_root: self.library()?.root().to_string_lossy().to_string(),
            initialized: self.settings()?.initialized,
            last_scan_at: self.db.latest_scan_global()?,
            updates: changes.updates,
        })
    }

    /// Bundle a secret-free diagnostics report (doctor checks, agent list,
    /// masked MCP servers, dashboard stats) into a single JSON file for user
    /// initiated bug reports. Never includes settings, env/header values,
    /// tokens or skill file contents.
    pub fn export_diagnostics(&self, out_path: &Path) -> Result<DiagnosticsExport> {
        let home = self.config.home.to_string_lossy().to_string();
        let doctor = self.doctor()?;
        let agents = self.list_agents()?;
        let mut mcp_servers = crate::mcp::list_servers(self)?;
        // URL query strings and stdio argv can carry credentials that never
        // touch the secret store (e.g. `?token=...`, `--api-key <value>`).
        // Strip them here so the export keeps its "no secrets" promise.
        for server in &mut mcp_servers {
            if let Some(url) = &server.url {
                server.url = Some(crate::redact::redact_url(url));
            }
            server.args = crate::redact::redact_args(&server.args);
        }
        let dashboard = self.dashboard()?;
        let skills = self.list_skills()?;
        let generated_at = util::now();
        let mut report = serde_json::json!({
            "kind": "agenthub-diagnostics",
            "appVersion": APP_VERSION,
            "generatedAt": generated_at,
            "doctor": doctor,
            "agents": agents,
            "mcpServers": mcp_servers,
            "dashboard": dashboard,
            "skillSummary": {
                "total": skills.len(),
            },
        });
        // Fold the home directory prefix everywhere (doctor details, skill
        // roots, distribution target paths) so the report does not disclose
        // the local username or directory layout.
        fold_home_paths(&mut report, &home);
        let bytes = serde_json::to_vec_pretty(&report)?;
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(out_path, &bytes)?;
        Ok(DiagnosticsExport {
            path: out_path.to_path_buf(),
            bytes: bytes.len(),
            generated_at,
        })
    }

    pub fn doctor(&self) -> Result<DoctorReport> {
        let mut checks = Vec::new();
        let library = self.library()?;
        let library_ok = util::is_writable_dir(library.root());
        checks.push(DoctorCheck {
            name: "library".to_string(),
            status: if library_ok { "ok" } else { "error" }.to_string(),
            detail: library.root().to_string_lossy().to_string(),
            hint: if library_ok {
                None
            } else {
                Some("Choose a writable library directory in Settings.".to_string())
            },
        });
        let integrity: Option<String> = self
            .db
            .conn()
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .ok();
        checks.push(DoctorCheck {
            name: "database".to_string(),
            status: if integrity.as_deref() == Some("ok") {
                "ok"
            } else {
                "error"
            }
            .to_string(),
            detail: format!(
                "{} ({})",
                self.db.path().display(),
                integrity.unwrap_or_else(|| "unknown".to_string())
            ),
            hint: None,
        });
        let data_writable = util::is_writable_dir(&self.config.data_dir);
        checks.push(DoctorCheck {
            name: "data_dir".to_string(),
            status: if data_writable { "ok" } else { "error" }.to_string(),
            detail: self.config.data_dir.to_string_lossy().to_string(),
            hint: None,
        });
        let git_ok = std::process::Command::new("git")
            .arg("--version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        checks.push(DoctorCheck {
            name: "git".to_string(),
            status: if git_ok { "ok" } else { "warning" }.to_string(),
            detail: if git_ok {
                "git found; Git imports enabled".to_string()
            } else {
                "git not found; Git imports unavailable".to_string()
            },
            hint: None,
        });
        let agents = self.list_agents()?;
        let mut agent_checks = Vec::new();
        for agent in &agents {
            let adapter = find_adapter(&agent.adapter_id);
            let detection = adapter
                .as_ref()
                .map(|adapter| adapter.detect(&self.config.home));
            agent_checks.push(AgentDoctorCheck {
                key: agent.key.clone(),
                name: agent.name.clone(),
                status: agent.status,
                install_evidence: detection.map(|d| d.evidence).unwrap_or_default(),
                skill_roots: agent
                    .skill_roots
                    .iter()
                    .map(|root| root.path.clone())
                    .collect(),
                mcp_targets: agent.mcp_targets.iter().map(|target| target.path.clone()).collect(),
                notes: agent.notes.clone(),
            });
        }
        let ok = checks.iter().all(|check| check.status != "error");
        Ok(DoctorReport {
            ok,
            checks,
            version: APP_VERSION.to_string(),
            home: self.config.data_dir.to_string_lossy().to_string(),
            library_root: self.library()?.root().to_string_lossy().to_string(),
            database_path: self.db.path().to_string_lossy().to_string(),
            agents: agent_checks,
        })
    }

    pub fn bootstrap(&self) -> Result<Bootstrap> {
        Ok(Bootstrap {
            settings: self.settings()?,
            agents: self.list_agents()?,
            platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
            core_version: APP_VERSION.to_string(),
            project_roots: self
                .project_roots()?
                .iter()
                .map(|path| path.to_string_lossy().to_string())
                .collect(),
        })
    }

    // -- plugins (read-only registry) --------------------------------------

    pub fn sync_plugins(&self) -> Result<Vec<PluginRecordView>> {
        let _runtime = self.runtime_guard()?;
        self.sync_agents()?;
        for row in self.db.list_agents()? {
            let Some(adapter) = find_adapter(&row.adapter_id) else {
                continue;
            };
            let support = adapter.plugin_support();
            if matches!(
                support,
                PluginSupport::DiscoveryOnly
                    | PluginSupport::FileManaged
                    | PluginSupport::ManualOnly
            ) {
                for discovered in adapter.discover_plugins(&self.config.home, &row.id) {
                    self.db.upsert_plugin(&crate::db::PluginRow {
                        id: util::new_id(),
                        agent_id: discovered.agent_id,
                        name: discovered.name,
                        version: discovered.version,
                        source: discovered.source,
                        install_state: discovered.install_state,
                        managed_by: support.as_str().to_string(),
                        permissions: discovered.permissions,
                        official_url: discovered.official_url,
                        discovered_path: discovered.discovered_path,
                        metadata: serde_json::json!({ "notes": discovered.notes }).to_string(),
                        updated_at: util::now(),
                    })?;
                }
            }
        }
        let agents = self.db.list_agents()?;
        let agent_map: HashMap<String, String> = agents
            .iter()
            .map(|row| (row.key.clone(), row.name.clone()))
            .collect();
        let mut out = Vec::new();
        for row in self.db.list_plugins()? {
            let agent = self.db.get_agent(&row.agent_id)?;
            let agent_key = agent
                .as_ref()
                .map(|agent| agent.key.clone())
                .unwrap_or_default();
            let notes: Vec<String> = serde_json::from_str::<serde_json::Value>(&row.metadata)
                .ok()
                .and_then(|value| {
                    value
                        .get("notes")
                        .and_then(|notes| serde_json::from_value(notes.clone()).ok())
                })
                .unwrap_or_default();
            let _ = agent_map.get(&agent_key);
            out.push(PluginRecordView {
                id: row.id,
                agent_id: row.agent_id,
                agent_key,
                agent_name: agent.map(|agent| agent.name).unwrap_or_default(),
                name: row.name,
                version: row.version,
                source: row.source,
                install_state: row.install_state,
                managed_by: PluginSupport::parse(&row.managed_by),
                permissions: row.permissions,
                official_url: row.official_url,
                discovered_path: row.discovered_path,
                notes,
                updated_at: row.updated_at,
            });
        }
        Ok(out)
    }

    // -- profiles ----------------------------------------------------------

    fn seed_profiles(&self) -> Result<()> {
        if !self.db.list_profiles()?.is_empty() {
            return Ok(());
        }
        let now = util::now();
        for (name, description) in [
            ("Coding", "Skills and MCP servers used while writing code."),
            ("Research", "Discovery and synthesis capabilities."),
            ("Writing", "Long-form writing and editing capabilities."),
            ("Marketing", "Campaign, content and growth capabilities."),
        ] {
            self.db.insert_profile(
                &util::new_id(),
                name,
                description,
                true,
                &now,
            )?;
        }
        Ok(())
    }

    pub fn list_profiles(&self) -> Result<Vec<ProfileView>> {
        Ok(self
            .db
            .list_profiles()?
            .into_iter()
            .map(profile_view)
            .collect())
    }

    pub fn upsert_profile(&self, request: ProfileUpsertRequest) -> Result<ProfileView> {
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        if request.name.trim().is_empty() {
            return Err(Error::msg("profile name cannot be empty"));
        }
        // Validate every item capability BEFORE touching stored state: the
        // update must be all-or-nothing (no partially saved profile when an
        // item references a capability that no longer exists).
        for item in &request.items {
            let capability = self
                .db
                .get_capability(&item.capability_id)?
                .ok_or_else(|| Error::not_found("profile item capability is missing"))?;
            let _ = capability;
        }
        let now = util::now();
        let id = match &request.id {
            Some(id) => {
                self.db
                    .update_profile(id, request.name.trim(), request.description.as_deref().unwrap_or(""))?;
                id.clone()
            }
            None => {
                let id = util::new_id();
                self.db.insert_profile(&id, request.name.trim(), request.description.as_deref().unwrap_or(""), false, &now)?;
                id
            }
        };
        // Replace the item set inside one transaction so a failure part-way
        // through cannot leave the profile with a half-deleted item list.
        // `unchecked_transaction` opens BEGIN on the shared connection, so the
        // `self.db.*` writes below all join it until `commit`.
        let tx = self.db.conn().unchecked_transaction()?;
        self.db.delete_profile_items(&id)?;
        for item in &request.items {
            self.db.add_profile_item(
                &id,
                &item.capability_id,
                item.enabled,
                &item.target_agent_keys,
            )?;
        }
        tx.commit()?;
        self.list_profiles()?
            .into_iter()
            .find(|profile| profile.id == id)
            .ok_or_else(|| Error::not_found("profile was not saved"))
    }

    pub fn delete_profile(&self, id: &str) -> Result<()> {
        let _runtime = self.runtime_guard()?;
        self.db.delete_profile(id)
    }

    pub fn plan_profile_apply(&self, profile_id: &str) -> Result<OperationPlan> {
        let profiles = self.list_profiles()?;
        let profile = profiles
            .into_iter()
            .find(|profile| profile.id == profile_id)
            .ok_or_else(|| Error::not_found("profile does not exist"))?;
        let mut items: Vec<PlanItem> = Vec::new();
        let mut warnings = Vec::new();
        let mut restarts = Vec::new();
        let installed_agents: HashMap<String, String> = self
            .list_agents()?
            .into_iter()
            .filter(|agent| {
                matches!(
                    agent.status,
                    AgentStatus::Installed | AgentStatus::VerificationRequired
                )
            })
            .map(|agent| (agent.key, agent.id))
            .collect();
        for item in profile.items.iter().filter(|item| item.enabled) {
            if item.kind != CapabilityKind::Skill {
                warnings.push(format!(
                    "{} is a {:?} capability; distribution of this kind is not available yet and was skipped.",
                    item.name, item.kind
                ));
                continue;
            }
            let target_ids: Vec<String> = if item.target_agent_keys.is_empty() {
                installed_agents.values().cloned().collect()
            } else {
                item.target_agent_keys
                    .iter()
                    .filter_map(|key| installed_agents.get(key).cloned())
                    .collect()
            };
            if target_ids.is_empty() {
                warnings.push(format!("No installed agent targets for {}.", item.name));
                continue;
            }
            let plan = self.plan_install(InstallRequest {
                capability_id: item.capability_id.clone(),
                version_id: None,
                agent_ids: target_ids,
                strategy: None,
                force: false,
            })?;
            warnings.extend(plan.warnings);
            restarts.extend(plan.requires_restart_agents);
            items.extend(plan.items);
        }
        if items.is_empty() {
            return Err(Error::conflict(
                "profile has no distributable items for the currently installed agents",
            ));
        }
        let _ = warnings;
        self.persist_plan(
            OperationKind::ProfileApply,
            format!("Apply profile {}", profile.name),
            items,
            warnings,
            restarts,
            false,
        )
    }

    // -- capability health, audits, dependencies, validation ----------------

    fn resolve_version(
        &self,
        capability_id: &str,
        requested: Option<&str>,
    ) -> Result<(crate::db::CapabilityRow, crate::db::VersionRow)> {
        let capability = self
            .db
            .get_capability(capability_id)?
            .ok_or_else(|| Error::not_found("skill does not exist"))?;
        if capability.kind != "skill" {
            return Err(Error::unsupported("only skill versions can be validated"));
        }
        let version_id = requested
            .map(str::to_string)
            .or_else(|| capability.current_version_id.clone())
            .ok_or_else(|| Error::msg("skill has no version"))?;
        let version = self
            .db
            .get_version(&version_id)?
            .ok_or_else(|| Error::not_found("version does not exist"))?;
        if version.capability_id != capability.id {
            return Err(Error::msg("version does not belong to the skill"));
        }
        Ok((capability, version))
    }

    pub fn audit_skill(&self, request: AuditRequest) -> Result<CapabilityAudit> {
        let (capability, version) =
            self.resolve_version(&request.capability_id, request.version_id.as_deref())?;
        let root = PathBuf::from(&version.storage_path);
        if !root.is_dir() {
            return Err(Error::not_found(format!(
                "library copy is missing: {}",
                root.display()
            )));
        }
        let kind = request.kind.unwrap_or_else(|| "static".to_string());
        if kind != "static" && kind != "environment" {
            return Err(Error::msg("audit kind must be static or environment"));
        }
        let result = if kind == "environment" {
            let deps = crate::deps::check_skill_dependencies(&root);
            crate::audit::AuditResult {
                status: deps.status,
                risk: deps.risk,
                summary: deps.summary,
                findings: Vec::new(),
            }
        } else {
            crate::audit::audit_skill_dir(&root)
        };
        let row = crate::db::AuditRow {
            id: util::new_id(),
            capability_id: capability.id.clone(),
            version_id: version.id.clone(),
            kind: kind.clone(),
            status: result.status.clone(),
            risk: result.risk.clone(),
            summary: result.summary.clone(),
            findings: serde_json::to_string(&result.findings)?,
            created_at: util::now(),
        };
        self.db.insert_audit(&row)?;
        crate::ops::audit_log(
            &self.library()?,
            "capability.audit",
            serde_json::json!({
                "capabilityId": capability.id,
                "version": version.version_label,
                "kind": kind,
                "status": result.status,
                "risk": result.risk,
            }),
        );
        Ok(CapabilityAudit {
            id: row.id,
            capability_id: capability.id,
            version_id: version.id,
            version_label: version.version_label,
            kind,
            status: result.status,
            risk: result.risk,
            summary: result.summary,
            findings: result.findings,
            created_at: row.created_at,
        })
    }

    pub fn skill_dependencies(&self, request: AuditRequest) -> Result<DependencyReport> {
        let (capability, version) =
            self.resolve_version(&request.capability_id, request.version_id.as_deref())?;
        let root = PathBuf::from(&version.storage_path);
        if !root.is_dir() {
            return Err(Error::not_found(format!(
                "library copy is missing: {}",
                root.display()
            )));
        }
        let result = crate::deps::check_skill_dependencies(&root);
        let checked_at = util::now();
        self.db.insert_dependency_report(&crate::db::DependencyRow {
            id: util::new_id(),
            capability_id: capability.id.clone(),
            version_id: version.id.clone(),
            status: result.status.clone(),
            risk: result.risk.clone(),
            summary: result.summary.clone(),
            items: serde_json::to_string(&result.items)?,
            checked_at: checked_at.clone(),
        })?;
        Ok(DependencyReport {
            capability_id: capability.id,
            version_id: version.id,
            status: result.status,
            risk: result.risk,
            summary: result.summary,
            items: result.items,
            checked_at,
        })
    }

    pub fn list_audits(&self, capability_id: &str, limit: usize) -> Result<Vec<CapabilityAudit>> {
        let rows = self.db.list_audits(capability_id, limit)?;
        let mut out = Vec::new();
        for row in rows {
            let version_label = self
                .db
                .get_version(&row.version_id)?
                .map(|version| version.version_label)
                .unwrap_or_default();
            let findings = serde_json::from_str(&row.findings).unwrap_or_default();
            out.push(CapabilityAudit {
                id: row.id,
                capability_id: row.capability_id,
                version_id: row.version_id,
                version_label,
                kind: row.kind,
                status: row.status,
                risk: row.risk,
                summary: row.summary,
                findings,
                created_at: row.created_at,
            });
        }
        Ok(out)
    }

    pub fn list_validations(&self, capability_id: &str, limit: usize) -> Result<Vec<ValidationRun>> {
        let rows = self.db.list_validation_runs(capability_id, limit)?;
        let mut out = Vec::new();
        for row in rows {
            let version_label = self
                .db
                .get_version(&row.version_id)?
                .map(|version| version.version_label)
                .unwrap_or_default();
            let agent = match &row.agent_id {
                Some(agent_id) => self.db.get_agent(agent_id)?,
                None => None,
            };
            let verifier_agent = match &row.verifier_agent_id {
                Some(agent_id) => self.db.get_agent(agent_id)?,
                None => None,
            };
            // Stale = the verifier agent's current version no longer matches
            // the version captured when the evidence was recorded.
            let stale = match (&row.verifier_agent_id, &row.verifier_agent_version) {
                (Some(agent_id), Some(recorded)) if !recorded.trim().is_empty() => {
                    match self.db.latest_agent_version(agent_id)?.and_then(|row| row.version) {
                        Some(current) if !current.trim().is_empty() => current != *recorded,
                        _ => false,
                    }
                }
                _ => false,
            };
            out.push(ValidationRun {
                id: row.id,
                capability_id: row.capability_id,
                version_id: row.version_id,
                version_label,
                agent_id: row.agent_id,
                agent_key: agent.as_ref().map(|agent| agent.key.clone()),
                agent_name: agent.map(|agent| agent.name),
                kind: row.kind,
                status: row.status,
                case_name: row.case_name,
                notes: row.notes,
                evidence: row.evidence,
                actor: "user".to_string(),
                created_at: row.created_at,
                verifier_agent_id: row.verifier_agent_id,
                verifier_agent_key: verifier_agent.as_ref().map(|agent| agent.key.clone()),
                verifier_agent_name: verifier_agent.map(|agent| agent.name),
                verifier_agent_version: row.verifier_agent_version,
                verifier_role: if row.verifier_role.trim().is_empty() {
                    "verified".to_string()
                } else {
                    row.verifier_role
                },
                stale,
            });
        }
        Ok(out)
    }

    pub fn record_validation(&self, request: ValidationRequest) -> Result<ValidationRun> {
        let _runtime = self.runtime_guard()?;
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let allowed = ["passed", "failed", "needs_attention", "unverified"];
        if !allowed.contains(&request.status.as_str()) {
            return Err(Error::msg(
                "validation status must be passed, failed, needs_attention or unverified",
            ));
        }
        if request.case_name.trim().is_empty() {
            return Err(Error::msg("a validation case name is required"));
        }
        let (capability, version) =
            self.resolve_version(&request.capability_id, request.version_id.as_deref())?;
        if let Some(agent_id) = &request.agent_id {
            self.db
                .get_agent(agent_id)?
                .ok_or_else(|| Error::not_found("agent does not exist"))?;
        }
        let kind = request.kind.unwrap_or_else(|| "manual".to_string());
        if !["manual", "static", "environment", "regression"].contains(&kind.as_str()) {
            return Err(Error::msg("invalid validation kind"));
        }
        let verifier_role = request
            .verifier_role
            .clone()
            .unwrap_or_else(|| "verified".to_string());
        if !crate::collab::VERIFIER_ROLES.contains(&verifier_role.as_str()) {
            return Err(Error::msg(format!(
                "verifier role must be one of {}",
                crate::collab::VERIFIER_ROLES.join(", ")
            )));
        }
        let verifier_version = match &request.verifier_agent_id {
            Some(agent_id) => {
                let agent = self
                    .db
                    .get_agent(agent_id)?
                    .ok_or_else(|| Error::not_found("verifier agent does not exist"))?;
                let _ = agent;
                self.db
                    .latest_agent_version(agent_id)?
                    .and_then(|row| row.version)
            }
            None => None,
        };
        let id = util::new_id();
        let created_at = util::now();
        self.db.insert_validation_run(&crate::db::ValidationRow {
            id: id.clone(),
            capability_id: capability.id.clone(),
            version_id: version.id.clone(),
            agent_id: request.agent_id.clone(),
            kind: kind.clone(),
            status: request.status.clone(),
            case_name: request.case_name.clone(),
            notes: request.notes.clone().unwrap_or_default(),
            evidence: request.evidence.clone().unwrap_or_default(),
            created_at: created_at.clone(),
            verifier_agent_id: request.verifier_agent_id.clone(),
            verifier_agent_version: verifier_version.clone(),
            verifier_role: verifier_role.clone(),
        })?;
        crate::ops::audit_log(
            &self.library()?,
            "capability.validation",
            serde_json::json!({
                "capabilityId": capability.id,
                "version": version.version_label,
                "agentId": request.agent_id,
                "verifierAgentId": request.verifier_agent_id,
                "verifierRole": verifier_role,
                "verifierVersion": verifier_version,
                "status": request.status,
                "case": request.case_name,
            }),
        );
        let (agent_key, agent_name) = match &request.agent_id {
            Some(agent_id) => {
                let agent = self
                    .db
                    .get_agent(agent_id)?
                    .ok_or_else(|| Error::not_found("agent does not exist"))?;
                (Some(agent.key), Some(agent.name))
            }
            None => (None, None),
        };
        let (verifier_agent_key, verifier_agent_name) = match &request.verifier_agent_id {
            Some(agent_id) => {
                let agent = self
                    .db
                    .get_agent(agent_id)?
                    .ok_or_else(|| Error::not_found("verifier agent does not exist"))?;
                (Some(agent.key), Some(agent.name))
            }
            None => (None, None),
        };
        Ok(ValidationRun {
            id,
            capability_id: capability.id,
            version_id: version.id,
            version_label: version.version_label,
            agent_id: request.agent_id,
            agent_key,
            agent_name,
            kind,
            status: request.status,
            case_name: request.case_name,
            notes: request.notes.unwrap_or_default(),
            evidence: request.evidence.unwrap_or_default(),
            actor: "user".to_string(),
            created_at,
            verifier_agent_id: request.verifier_agent_id,
            verifier_agent_key,
            verifier_agent_name,
            verifier_agent_version: verifier_version,
            verifier_role,
            stale: false,
        })
    }

    pub fn skill_health(&self, capability_id: &str) -> Result<CapabilityHealth> {
        let capability = self
            .db
            .get_capability(capability_id)?
            .ok_or_else(|| Error::not_found("skill does not exist"))?;
        if capability.kind != "skill" {
            return Err(Error::unsupported("only skills have health records"));
        }
        let version = match &capability.current_version_id {
            Some(version_id) => self.db.get_version(version_id)?,
            None => None,
        };
        let Some(version) = version else {
            return Ok(CapabilityHealth {
                capability_id: capability.id.clone(),
                slug: capability.slug.clone(),
                name: capability.name.clone(),
                description: capability.description.clone(),
                version_label: String::new(),
                status: HealthState::NotDeployed,
                reasons: vec!["skill has no stored version".to_string()],
                audit: None,
                environment: None,
                validations: Vec::new(),
                installation_count: 0,
                agent_keys: Vec::new(),
                verified_agent_keys: Vec::new(),
                last_checked_at: None,
            });
        };
        let audit = self
            .db
            .latest_audit(&capability.id, &version.id, "static")?
            .map(|row| CapabilityAudit {
                id: row.id,
                capability_id: row.capability_id,
                version_id: row.version_id,
                version_label: version.version_label.clone(),
                kind: row.kind,
                status: row.status,
                risk: row.risk,
                summary: row.summary,
                findings: serde_json::from_str(&row.findings).unwrap_or_default(),
                created_at: row.created_at,
            });
        let environment = self
            .db
            .latest_dependency_report(&capability.id, &version.id)?
            .map(|row| DependencyReport {
                capability_id: row.capability_id,
                version_id: row.version_id,
                status: row.status,
                risk: row.risk,
                summary: row.summary,
                items: serde_json::from_str(&row.items).unwrap_or_default(),
                checked_at: row.checked_at,
            });
        let validations: Vec<ValidationRun> = self
            .list_validations(&capability.id, 100)?
            .into_iter()
            .filter(|run| run.version_id == version.id)
            .collect();
        let installations: Vec<InstallationRow> = self
            .db
            .list_installations_for_capability(&capability.id)?
            .into_iter()
            .filter(|row| row.kind == "skill")
            .collect();
        let mut agent_keys = Vec::new();
        for installation in &installations {
            if let Some(agent) = self.db.get_agent(&installation.agent_id)? {
                agent_keys.push(agent.key);
            }
        }
        agent_keys.sort();
        agent_keys.dedup();
        let (status, reasons) =
            crate::validation::derive_health(audit.as_ref(), environment.as_ref(), &validations, &agent_keys);
        let verified_agent_keys: Vec<String> = validations
            .iter()
            .filter(|run| run.status == "passed" && run.kind == "manual")
            .filter_map(|run| run.agent_key.clone())
            .collect();
        let last_checked_at = [
            audit.as_ref().map(|audit| audit.created_at.clone()),
            environment.as_ref().map(|deps| deps.checked_at.clone()),
            validations.first().map(|run| run.created_at.clone()),
        ]
        .into_iter()
        .flatten()
        .max();
        Ok(CapabilityHealth {
            capability_id: capability.id,
            slug: capability.slug,
            name: capability.name,
            description: capability.description,
            version_label: version.version_label,
            status,
            reasons,
            audit,
            environment,
            validations,
            installation_count: installations.len(),
            agent_keys,
            verified_agent_keys,
            last_checked_at,
        })
    }

    pub fn health_overview(&self) -> Result<HealthOverview> {
        let skills = self.list_skills()?;
        let mut capabilities = Vec::new();
        for skill in &skills {
            capabilities.push(self.skill_health(&skill.id)?);
        }
        let mut summary = HealthSummary {
            total: capabilities.len(),
            verified: 0,
            unverified: 0,
            needs_attention: 0,
            failed: 0,
            not_deployed: 0,
            last_checked_at: None,
        };
        for capability in &capabilities {
            match capability.status {
                HealthState::Verified => summary.verified += 1,
                HealthState::Unverified => summary.unverified += 1,
                HealthState::NeedsAttention => summary.needs_attention += 1,
                HealthState::Failed => summary.failed += 1,
                HealthState::NotDeployed => summary.not_deployed += 1,
            }
            if let Some(checked_at) = &capability.last_checked_at {
                if summary
                    .last_checked_at
                    .as_ref()
                    .map(|current| checked_at > current)
                    .unwrap_or(true)
                {
                    summary.last_checked_at = Some(checked_at.clone());
                }
            }
        }
        capabilities.sort_by_key(|a| a.name.to_lowercase());
        Ok(HealthOverview {
            summary,
            capabilities,
        })
    }

    /// Compute and persist the impact of moving a capability from one version to
    /// another. Used both by the UI preview and by plan generation.
    pub fn preview_update(&self, request: ImpactRequest) -> Result<UpdateImpact> {
        let (capability, to_version) =
            self.resolve_version(&request.capability_id, Some(&request.to_version_id))?;
        let installations = self
            .db
            .list_installations_for_capability(&capability.id)?;
        let from_version_id = match &request.from_version_id {
            Some(version_id) => version_id.clone(),
            None => installations
                .iter()
                .filter_map(|row| row.version_id.clone())
                .next()
                .or_else(|| capability.current_version_id.clone())
                .ok_or_else(|| Error::msg("no installed version to compare against"))?,
        };
        if from_version_id == to_version.id {
            return Err(Error::conflict("target version is already the compared version"));
        }
        if let Some(row) =
            self.db
                .latest_impact(&capability.id, &from_version_id, &to_version.id)?
        {
            if let Ok(mut impact) = serde_json::from_str::<UpdateImpact>(&row.payload) {
                self.attach_impact_scope(&mut impact, &installations)?;
                return Ok(impact);
            }
        }
        let from_version = self
            .db
            .get_version(&from_version_id)?
            .ok_or_else(|| Error::not_found("from version does not exist"))?;
        let old_root = PathBuf::from(&from_version.storage_path);
        let new_root = PathBuf::from(&to_version.storage_path);
        if !old_root.is_dir() || !new_root.is_dir() {
            return Err(Error::not_found("one of the library versions is missing on disk"));
        }
        let result = crate::impact::analyze_impact(&old_root, &new_root);
        let mut impact = UpdateImpact {
            id: util::new_id(),
            capability_id: capability.id.clone(),
            from_version_id: from_version.id.clone(),
            from_version_label: from_version.version_label.clone(),
            to_version_id: to_version.id.clone(),
            to_version_label: to_version.version_label.clone(),
            risk: result.risk,
            summary: result.summary,
            file_changes: result.file_changes,
            classes: result.classes,
            findings: result.findings,
            affected_installation_count: 0,
            affected_agent_keys: Vec::new(),
            affected_project_roots: Vec::new(),
            requires_revalidation: result.requires_revalidation,
            created_at: util::now(),
        };
        self.attach_impact_scope(&mut impact, &installations)?;
        self.db.insert_impact(&crate::db::ImpactRow {
            id: impact.id.clone(),
            capability_id: impact.capability_id.clone(),
            from_version_id: impact.from_version_id.clone(),
            to_version_id: impact.to_version_id.clone(),
            risk: impact.risk.clone(),
            summary: impact.summary.clone(),
            payload: serde_json::to_string(&impact)?,
            created_at: impact.created_at.clone(),
        })?;
        Ok(impact)
    }

    fn attach_impact_scope(
        &self,
        impact: &mut UpdateImpact,
        installations: &[InstallationRow],
    ) -> Result<()> {
        let project_roots = self.project_roots()?;
        let mut agent_keys = Vec::new();
        let mut roots = Vec::new();
        for installation in installations {
            if let Some(agent) = self.db.get_agent(&installation.agent_id)? {
                agent_keys.push(agent.key);
            }
            for root in &project_roots {
                if Path::new(&installation.target_path).starts_with(root) {
                    roots.push(root.to_string_lossy().to_string());
                }
            }
        }
        agent_keys.sort();
        agent_keys.dedup();
        roots.sort();
        roots.dedup();
        impact.affected_installation_count = installations.len();
        impact.affected_agent_keys = agent_keys;
        impact.affected_project_roots = roots;
        Ok(())
    }

    pub fn agent_health_report(&self, record: bool) -> Result<AgentHealthReport> {
        self.sync_agents()?;
        let agents = self.list_agents()?;
        let mut out = Vec::new();
        for agent in agents {
            let version = match &agent.app_path {
                Some(app_path) => crate::agent_health::detect_app_version(Path::new(app_path)),
                None => None,
            };
            let version = match version {
                Some(version) => Some(version),
                None if agent.key == "dsh" => crate::agent_health::detect_binary_version("dsh"),
                None => None,
            };
            let latest = if record {
                Some(self.db.record_agent_version(
                    &agent.id,
                    version.as_deref(),
                    &agent.key,
                )?)
            } else {
                self.db.latest_agent_version(&agent.id)?
            };
            let mut notes = agent.notes.clone();
            let version_changed = latest.as_ref().map(|row| row.changed).unwrap_or(false);
            if version_changed {
                if let Some(row) = &latest {
                    notes.push(format!(
                        "Agent version changed from {} to {}; re-run scan and re-record validation evidence.",
                        row.previous_version.clone().unwrap_or_else(|| "unknown".to_string()),
                        row.version.clone().unwrap_or_else(|| "unknown".to_string())
                    ));
                }
            }
            let stale_validation_count = self.db.count_stale_validations_for_verifier(
                &agent.id,
                latest.as_ref().and_then(|row| row.version.as_deref()),
            )?;
            if stale_validation_count > 0 {
                notes.push(format!(
                    "{} passed validation record(s) were produced with a different {} version; re-validate.",
                    stale_validation_count, agent.name
                ));
            }
            if agent
                .skill_roots
                .iter()
                .all(|root| !root.exists)
            {
                notes.push("No skill root exists on disk yet.".to_string());
            }
            out.push(AgentHealth {
                agent_id: agent.id,
                agent_key: agent.key,
                agent_name: agent.name,
                status: agent.status,
                version: latest.as_ref().and_then(|row| row.version.clone()),
                previous_version: latest.as_ref().and_then(|row| row.previous_version.clone()),
                version_changed,
                version_changed_at: latest
                    .as_ref()
                    .filter(|row| row.changed)
                    .map(|row| row.detected_at.clone()),
                paths_ok: agent
                    .skill_roots
                    .iter()
                    .any(|root| root.exists)
                    || agent.mcp_targets.iter().any(|target| target.exists),
                stale_validation_count,
                notes,
                checked_at: latest
                    .as_ref()
                    .map(|row| row.detected_at.clone())
                    .unwrap_or_else(util::now),
            });
        }
        Ok(AgentHealthReport {
            checked_at: util::now(),
            agents: out,
        })
    }

    // -- collaboration layer (L1–L3) ---------------------------------------

    /// Record one tool call from the local MCP endpoint. Best-effort for read
    /// tools: holds the runtime lock because it writes the audit table, and
    /// returns Blocked when another mutating process owns the lock.
    pub fn collab_audit_tool(&self, tool: &str, ok: bool) -> Result<()> {
        let mut last_error = None;
        for attempt in 0..10 {
            match self.runtime_guard() {
                Ok(_runtime) => {
                    return self.db.insert_audit_event(
                        "agent",
                        "collab.tool.call",
                        None,
                        &serde_json::json!({ "tool": tool, "ok": ok }),
                    );
                }
                Err(err) => {
                    last_error = Some(err);
                    if attempt + 1 < 10 {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                }
            }
        }
        Err(last_error.unwrap_or_else(|| Error::blocked("runtime is busy")))
    }

    /// Import (idempotently) the embedded AgentHub bootstrap skill into the
    /// central library. Installing it into agents still goes through the
    /// regular plan → approval → apply path.
    pub fn collab_bootstrap_skill(&self) -> Result<Skill> {
        let _runtime = self.runtime_guard()?;
        crate::collab::ensure_bootstrap_skill(self)
    }

    /// Create or update a handoff under `<project>/.agenthub/handoffs/`.
    /// The project must be inside a registered project root. Writes hold the
    /// in-process write lock + cross-process runtime lock and record an audit
    /// event; no agent directory is touched.
    pub fn handoff_write(&self, project: &str, request: HandoffWriteRequest) -> Result<Handoff> {
        let project = crate::collab::authorize_project(self, Path::new(project))?;
        let _guard = self.write_lock.lock().map_err(|_| Error::msg("lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        let existing = match &request.id {
            Some(id) => Some(crate::collab::read_handoff_file(&project, id)?),
            None => None,
        };
        let mut handoff = crate::collab::build_handoff(request, existing)?;
        crate::collab::resolve_handoff_links(&project, &mut handoff)?;
        if handoff.from_agent_version.is_none() {
            if let Some(agent) = self.db.get_agent_by_key(&handoff.from_agent)? {
                handoff.from_agent_version = self
                    .db
                    .latest_agent_version(&agent.id)?
                    .and_then(|row| row.version);
            }
        }
        crate::collab::write_handoff_files(&project, &handoff)?;
        self.db.insert_audit_event(
            "agent",
            "collab.handoff.write",
            None,
            &serde_json::json!({
                "handoffId": handoff.id,
                "status": handoff.status,
                "fromAgent": handoff.from_agent,
                "toAgent": handoff.to_agent,
                "topic": handoff.topic,
                "parentId": handoff.parent_id,
            }),
        )?;
        Ok(handoff)
    }

    /// List handoff summaries for a registered project. Read-only: no locks.
    pub fn handoff_list(&self, project: &str) -> Result<Vec<HandoffSummary>> {
        let project = crate::collab::authorize_project(self, Path::new(project))?;
        crate::collab::list_handoff_files(&project)
    }

    /// List handoff summaries with optional status/agent/topic/query/limit
    /// filters. Read-only: no locks.
    pub fn handoff_list_filtered(
        &self,
        project: &str,
        filter: &HandoffListFilter,
    ) -> Result<Vec<HandoffSummary>> {
        let handoffs = self.handoff_list(project)?;
        crate::collab::filter_handoffs(handoffs, filter)
    }

    /// Existing handoffs that a new write should update or continue instead of
    /// duplicating. Read-only: no locks.
    pub fn handoff_similar(
        &self,
        project: &str,
        goal: &str,
        topic: Option<&str>,
        exclude_id: Option<&str>,
    ) -> Result<Vec<HandoffSummary>> {
        let project = crate::collab::authorize_project(self, Path::new(project))?;
        crate::collab::find_similar_handoffs(&project, goal, topic, exclude_id)
    }

    /// Read one handoff for a registered project. Read-only: no locks.
    pub fn handoff_read(&self, project: &str, id: &str) -> Result<Handoff> {
        let project = crate::collab::authorize_project(self, Path::new(project))?;
        crate::collab::read_handoff_file(&project, id)
    }

    // -- MCP (implemented in mcp.rs) ---------------------------------------
    pub fn mcp_servers(&self) -> Result<Vec<McpServerView>> {
        crate::mcp::list_servers(self)
    }

    pub fn mcp_discover(&self, agent_ids: Option<Vec<String>>) -> Result<Vec<DiscoveredMcp>> {
        crate::mcp::discover(self, agent_ids)
    }

    pub fn mcp_upsert(&self, request: McpUpsertRequest) -> Result<McpServerView> {
        let _runtime = self.runtime_guard()?;
        crate::mcp::upsert(self, request)
    }

    pub fn mcp_import(&self, request: McpImportRequest) -> Result<McpServerView> {
        let _runtime = self.runtime_guard()?;
        crate::mcp::import(self, request)
    }

    pub fn mcp_plan_distribute(&self, request: McpDistributeRequest) -> Result<OperationPlan> {
        crate::mcp::plan_distribute(self, request)
    }

    pub fn mcp_plan_remove(&self, server_id: &str, agent_ids: Vec<String>) -> Result<OperationPlan> {
        crate::mcp::plan_remove(self, server_id, agent_ids)
    }

    pub fn mcp_secret_states(&self, server_id: &str) -> Result<Vec<SecretState>> {
        let server = self
            .db
            .list_mcp()?
            .into_iter()
            .find(|row| row.id == server_id)
            .ok_or_else(|| Error::not_found("MCP server does not exist"))?;
        Ok(server
            .env_keys
            .iter()
            .map(|key| SecretState {
                key: key.clone(),
                present: crate::mcp::secret_present(server_id, key),
            })
            .collect())
    }

    pub fn mcp_set_secret(&self, server_id: &str, key: &str, value: &str) -> Result<()> {
        let server = self
            .db
            .list_mcp()?
            .into_iter()
            .find(|row| row.id == server_id)
            .ok_or_else(|| Error::not_found("MCP server does not exist"))?;
        if !server.env_keys.iter().any(|env_key| env_key == key) {
            return Err(Error::msg(format!(
                "'{key}' is not declared as an environment key for this MCP server"
            )));
        }
        crate::mcp::set_secret(server_id, key, value)
    }

    pub fn mcp_delete_secret(&self, server_id: &str, key: &str) -> Result<()> {
        crate::mcp::delete_secret(server_id, key)
    }

    // Internal accessors used by mcp.rs.
    pub(crate) fn db_ref(&self) -> &Database {
        &self.db
    }

    pub(crate) fn config_ref(&self) -> &CoreConfig {
        &self.config
    }

    pub(crate) fn persist_mcp_plan(
        &self,
        kind: OperationKind,
        summary: String,
        items: Vec<PlanItem>,
        warnings: Vec<String>,
        restarts: Vec<String>,
    ) -> Result<OperationPlan> {
        self.persist_plan(kind, summary, items, warnings, restarts, false)
    }

    pub(crate) fn mcp_row_to_view(
        &self,
        row: &McpRow,
        distributions: Vec<McpDistribution>,
    ) -> McpServerView {
        McpServerView {
            id: row.id.clone(),
            name: row.name.clone(),
            description: row.description.clone(),
            transport: McpTransport::parse(&row.transport),
            command: row.command.clone(),
            args: row.args.clone(),
            url: row.url.clone(),
            headers: row.headers.iter().cloned().collect(),
            env_keys: row.env_keys.clone(),
            credential_refs: row.credential_refs.clone(),
            created_at: row.created_at.clone(),
            updated_at: row.updated_at.clone(),
            distributions,
            issues: Vec::new(),
        }
    }

    // ------------------------------------------------------------------
    // My AI Stack (M1-A): stack items, detections, subscription records.
    //
    // These are application-local facts: all writes run under write_lock +
    // runtime_guard and are recorded in audit_events only (D-1). The ops.rs
    // Executor and the operations ledger are untouched — they govern real
    // agent-directory writes, which stack/subscription CRUD never performs.
    // ------------------------------------------------------------------

    fn subscription_view(row: SubscriptionRow) -> SubscriptionView {
        SubscriptionView {
            id: row.id,
            stack_item_id: row.stack_item_id,
            product_name: row.product_name,
            vendor: row.vendor,
            plan_name: row.plan_name,
            billing_type: row.billing_type,
            amount_minor: row.amount_minor,
            currency: row.currency,
            billing_period: row.billing_period,
            started_on: row.started_on,
            renews_on: row.renews_on,
            status: row.status,
            notes: row.notes,
            info_source: row.info_source,
            last_confirmed_at: row.last_confirmed_at,
            superseded_by: row.superseded_by,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }

    fn stack_item_view(
        row: &StackItemRow,
        detection_count: i64,
        subscription_count: i64,
    ) -> StackItemView {
        StackItemView {
            id: row.id.clone(),
            name: row.name.clone(),
            vendor: row.vendor.clone(),
            source: row.source.clone(),
            detection_state: row.detection_state.clone(),
            confirmed: row.confirmed,
            last_confirmed_at: row.last_confirmed_at.clone(),
            subscription_state: if subscription_count > 0 {
                "registered".to_string()
            } else {
                "none".to_string()
            },
            merged_into: row.merged_into.clone(),
            overlap_group: row.overlap_group.clone(),
            notes: row.notes.clone(),
            created_at: row.created_at.clone(),
            updated_at: row.updated_at.clone(),
            detection_count,
            subscription_count,
        }
    }

    fn audit_stack(&self, event_key: &str, detail: serde_json::Value) -> Result<()> {
        self.db.insert_audit_event("agenthub", event_key, None, &detail)
    }

    /// All stack items with derived detection/subscription counts. Read-only:
    /// no locks (single-engine contract).
    pub fn stack_items(&self) -> Result<Vec<StackItemView>> {
        let items = self.db.list_stack_items()?;
        let detections = self.db.list_stack_detections()?;
        let subscriptions = self.db.list_subscriptions()?;
        let count = |id: &str, rows: &[String]| -> i64 {
            rows.iter().filter(|other| other.as_str() == id).count() as i64
        };
        let detection_ids: Vec<String> =
            detections.iter().map(|row| row.stack_item_id.clone()).collect();
        let subscription_ids: Vec<String> =
            subscriptions.iter().map(|row| row.stack_item_id.clone()).collect();
        Ok(items
            .iter()
            .map(|row| {
                Self::stack_item_view(
                    row,
                    count(&row.id, &detection_ids),
                    count(&row.id, &subscription_ids),
                )
            })
            .collect())
    }

    /// One stack item with its detection facts, subscription records and the
    /// items merged into it (merge-group children).
    pub fn stack_item_detail(&self, id: &str) -> Result<StackItemDetail> {
        let row = self
            .db
            .get_stack_item(id)?
            .ok_or_else(|| Error::not_found(format!("stack item {id} does not exist")))?;
        let detections: Vec<StackDetectionView> = self
            .db
            .list_stack_detections_for_item(id)?
            .into_iter()
            .map(|row| StackDetectionView {
                id: row.id,
                stack_item_id: row.stack_item_id,
                adapter_key: row.adapter_key,
                agent_id: row.agent_id,
                detected_status: row.detected_status,
                evidence: serde_json::from_str::<Vec<String>>(&row.evidence_json)
                    .unwrap_or_default(),
                detected_at: row.detected_at,
            })
            .collect();
        let subscriptions: Vec<SubscriptionView> = self
            .db
            .list_subscriptions()?
            .into_iter()
            .filter(|row| row.stack_item_id == id)
            .map(Self::subscription_view)
            .collect();
        let merged_children: Vec<StackItemView> = self
            .stack_items()?
            .into_iter()
            .filter(|view| view.merged_into.as_deref() == Some(id))
            .collect();
        let subscription_count = subscriptions.len() as i64;
        let detection_count = detections.len() as i64;
        Ok(StackItemDetail {
            item: Self::stack_item_view(&row, detection_count, subscription_count),
            detections,
            subscriptions,
            merged_children,
        })
    }

    /// All registered subscription records.
    pub fn subscriptions(&self) -> Result<Vec<SubscriptionView>> {
        Ok(self
            .db
            .list_subscriptions()?
            .into_iter()
            .map(Self::subscription_view)
            .collect())
    }

    /// Spending overview with the default renewal look-ahead window.
    /// Cost Optimizer report (M2-A). Read-only: the rules engine is a pure
    /// function over the registered data and never touches the database or
    /// any agent directory. M2-A ships the engine and the read path; the
    /// thresholds/window configuration UI arrives with M2-B, so the report
    /// currently runs with the default config (renewal window 7 days, R2
    /// silent until a threshold is configured).
    pub fn optimizer_report(&self) -> Result<optimizer::OptimizerReport> {
        let settings = self.optimizer_settings()?;
        self.optimizer_report_with_config(optimizer::OptimizerConfig {
            cost_thresholds_minor: settings.cost_thresholds_minor,
            renewal_window_days: settings.renewal_window_days,
            today: Some(crate::util::today_local()),
        })
    }

    /// Same report with explicit rule parameters (R2 thresholds per currency,
    /// R3 window in days, frozen "today" for tests).
    pub fn optimizer_report_with_config(
        &self,
        config: optimizer::OptimizerConfig,
    ) -> Result<optimizer::OptimizerReport> {
        let items = self.stack_items()?;
        let subs: Vec<SubscriptionView> = self
            .db
            .list_subscriptions()?
            .into_iter()
            .map(Self::subscription_view)
            .collect();
        optimizer::build_report(&items, &subs, &config, &crate::util::now())
    }

    /// Scenario simulation (M2-A, R4). Pure arithmetic over the registered
    /// figures; nothing is written to the database and the result must never
    /// be presented as a realized saving (PRD §3).
    pub fn optimizer_simulate(
        &self,
        actions: Vec<optimizer::ScenarioAction>,
        config: optimizer::OptimizerConfig,
    ) -> Result<optimizer::OptimizerScenarioResult> {
        // Simulation needs no calendar date: it is pure arithmetic over the
        // registered figures, so the engine receives the config as given.
        let items = self.stack_items()?;
        let subs: Vec<SubscriptionView> = self
            .db
            .list_subscriptions()?
            .into_iter()
            .map(Self::subscription_view)
            .collect();
        optimizer::simulate(&items, &subs, &actions, &config, &crate::util::now())
    }

    /// Read the persisted optimizer rule parameters (M2-B). GUI and CLI both
    /// call this; corrupt or invalid stored values are errors, never silent
    /// fallbacks.
    pub fn optimizer_settings(&self) -> Result<optimizer::OptimizerSettings> {
        optimizer::OptimizerSettings::load(&|key| self.db.get_setting(key))
    }

    /// Validate and persist optimizer rule parameters. GUI and CLI share this
    /// one validation path, so neither surface can store what the other
    /// cannot read. Only provided fields change; omitted fields keep their
    /// stored value.
    /// Validate and persist optimizer rule parameters. The whole
    /// read-merge-validate-save cycle runs under the SAME cross-process
    /// runtime lock as every other mutating operation (M2-B review P1-3), so
    /// a concurrent CLI write can never interleave with the GUI's, and a
    /// caller holding the lock makes this fail busy instead of stomping over
    /// it. Only provided fields change; omitted fields keep their stored
    /// value. The CLI therefore never pre-merges the threshold table
    /// itself — it sends exactly the fields the user touched.
    pub fn update_optimizer_settings(
        &self,
        cost_thresholds_minor: Option<std::collections::BTreeMap<String, i64>>,
        renewal_window_days: Option<Option<i64>>,
    ) -> Result<optimizer::OptimizerSettings> {
        let _runtime = self.runtime_guard()?;
        let mut current = self.optimizer_settings()?;
        if let Some(thresholds) = cost_thresholds_minor {
            current.cost_thresholds_minor = thresholds;
        }
        if let Some(window) = renewal_window_days {
            current.renewal_window_days = window;
        }
        current.validate()?;
        // Atomic save: one settings-transaction block, not two independent
        // writes — a crash between them must not leave a half-updated pair.
        let thresholds_json = serde_json::to_string(&current.cost_thresholds_minor)
            .map_err(|e| Error::invalid_input(format!("cannot serialize thresholds: {e}")))?;
        let window_value = match current.renewal_window_days {
            Some(days) => days.to_string(),
            None => String::new(),
        };
        self.db.with_settings_transaction(|write| {
            write(optimizer::SETTINGS_KEY_THRESHOLDS, &thresholds_json)?;
            write(optimizer::SETTINGS_KEY_WINDOW, &window_value)
        })?;
        Ok(current)
    }

    pub fn spending_overview(&self) -> Result<SpendingOverview> {
        self.spending_overview_with_window(money::DEFAULT_UPCOMING_WINDOW_DAYS)
    }

    /// Spending overview (FR-3). Read-only. Semantics frozen in M0:
    ///
    /// - only `status=active` subscriptions with known amount, currency and a
    ///   foldable billing period contribute to per-currency equivalents;
    /// - hybrids contribute their known fixed fee part (UI must label that);
    /// - missing facts surface as `incomplete` (never filled with zeros);
    /// - usage-billed subscriptions without bills surface separately and are
    ///   never estimated;
    /// - currencies are never summed across codes;
    /// - renewals are derived from explicitly registered dates only.
    pub fn spending_overview_with_window(&self, upcoming_window_days: i64) -> Result<SpendingOverview> {
        if upcoming_window_days < 0 {
            return Err(Error::invalid_input(
                "upcoming renewal window must be non-negative",
            ));
        }
        let subscriptions = self.db.list_subscriptions()?;
        let today = crate::util::today_local();
        let window_end = crate::util::add_days(today, upcoming_window_days)
            .ok_or_else(|| Error::invalid_input("renewal window overflows the date range"))?;

        let mut counts = SubscriptionCounts {
            total: subscriptions.len() as i64,
            ..Default::default()
        };
        let mut by_currency: std::collections::BTreeMap<String, Vec<(money::CostLine, bool)>> =
            std::collections::BTreeMap::new();
        let mut upcoming = Vec::new();
        let mut renewals_unknown = Vec::new();
        let mut stale = Vec::new();
        let mut later = Vec::new();
        let mut incomplete: Vec<IncompleteItem> = Vec::new();
        let mut usage_without_bills = Vec::new();

        for row in subscriptions {
            let view = Self::subscription_view(row);
            match view.status.as_str() {
                "active" => counts.active += 1,
                "paused" => counts.paused += 1,
                "cancelled" => counts.cancelled += 1,
                "expired" => counts.expired += 1,
                _ => counts.unknown += 1,
            }
            if view.status != "active" {
                continue;
            }
            // Renewal classification over active subscriptions.
            match view.renews_on.as_deref() {
                Some(date) => {
                    let parsed = crate::util::parse_iso_date(date);
                    match parsed {
                        Some(d) if d >= today && d <= window_end => {
                            upcoming.push(view.clone());
                        }
                        Some(d) if d < today => stale.push(view.clone()),
                        Some(_) => later.push(view.clone()),
                        None => renewals_unknown.push(view.clone()),
                    }
                }
                None => renewals_unknown.push(view.clone()),
            }
            // Cost classification over active subscriptions.
            let mut missing: Vec<String> = Vec::new();
            match view.billing_type.as_str() {
                "usage" => {
                    if view.amount_minor.is_none() {
                        usage_without_bills.push(view.clone());
                    } else {
                        // A metered amount cannot be folded like a fixed fee.
                        missing.push("usage_not_foldable".to_string());
                    }
                }
                "unknown" => missing.push("billing_type".to_string()),
                "free" => {} // known zero-cost: no amount facts expected
                "subscription" | "hybrid" => {
                    if view.amount_minor.is_none() {
                        missing.push("amount".to_string());
                    }
                    if view
                        .currency
                        .as_deref()
                        .map(str::trim)
                        .filter(|c| !c.is_empty())
                        .is_none()
                    {
                        missing.push("currency".to_string());
                    }
                    let period = view
                        .billing_period
                        .as_deref()
                        .and_then(money::BillingPeriod::parse);
                    if period.is_none() {
                        missing.push("billing_period".to_string());
                    }
                    if let (Some(amount), Some(period)) =
                        (view.amount_minor, period)
                    {
                        if let Some(currency) = view.currency.clone() {
                            let is_hybrid = view.billing_type == "hybrid";
                            by_currency
                                .entry(currency)
                                .or_default()
                                .push((money::CostLine { amount_minor: amount, period }, is_hybrid));
                        }
                    }
                }
                other => {
                    return Err(Error::invalid_input(format!(
                        "unknown billing_type {:?} stored in subscription {}",
                        other, view.id
                    )));
                }
            }
            if !missing.is_empty() {
                incomplete.push(IncompleteItem {
                    subscription: view,
                    missing,
                });
            }
        }

        let mut by_currency_out = Vec::new();
        for (currency, lines) in by_currency {
            let cost_lines: Vec<money::CostLine> =
                lines.iter().map(|(line, _)| *line).collect();
            let total = money::aggregate_currency(&cost_lines)?;
            let hybrid_count = lines.iter().filter(|(_, hybrid)| *hybrid).count() as i64;
            by_currency_out.push(CurrencyBreakdown {
                currency,
                monthly_equivalent_minor: total.monthly_equivalent_minor,
                annual_equivalent_minor: total.annual_equivalent_minor,
                subscription_count: cost_lines.len() as i64,
                hybrid_count,
            });
        }

        Ok(SpendingOverview {
            by_currency: by_currency_out,
            upcoming_renewals: upcoming,
            renewals_unknown,
            stale_renewals: stale,
            later_renewals: later,
            incomplete,
            usage_without_bills,
            counts,
            generated_at: util::now(),
            upcoming_window_days,
        })
    }

    /// Refresh detection facts for every built-in adapter (read-only home
    /// inspection + one transactional database write; D-1 audit event).
    ///
    /// Attach resolution per adapter (frozen C2/I2a rules):
    /// 1. if the adapter already has a detection row whose attached item still
    ///    exists, keep that attachment and refresh the facts in place —
    ///    confirmed and merged items never receive duplicate entries;
    /// 2. otherwise attach to the oldest unconfirmed, unmerged, detected-source
    ///    item;
    /// 3. otherwise create a new unconfirmed `source=detected` item.
    ///
    /// Detection states are re-derived for every item afterwards (rules A/B/C).
    pub fn stack_refresh_detections(&self) -> Result<StackRefreshReport> {
        let now = util::now();
        let items_before = self.db.list_stack_items()?;
        let mut detections_before: HashMap<String, StackDetectionRow> = HashMap::new();
        for row in self.db.list_stack_detections()? {
            detections_before.insert(row.adapter_key.clone(), row);
        }

        let mut item_inserts: Vec<StackItemRow> = Vec::new();
        let mut detection_upserts: Vec<StackDetectionRow> = Vec::new();
        let detections_total = all_adapters().len();
        let mut items_created = 0usize;

        for adapter in all_adapters() {
            let detection = adapter.detect(&self.config.home);
            let status_str = match detection.status {
                AgentStatus::Installed => "installed",
                AgentStatus::NotInstalled => "not_installed",
                AgentStatus::Unsupported => "unsupported",
                AgentStatus::VerificationRequired => "verification_required",
                AgentStatus::Error => "error",
            };
            let agent_id = self
                .db
                .get_agent_by_key(adapter.key())?
                .map(|row| row.id);
            // Attach target: keep the existing stable attachment when its item
            // still exists (also covers confirmed and merged items — no
            // duplicates, P0-3/I2a); otherwise resolve rule-① candidate.
            let target = match detections_before.get(adapter.key()) {
                Some(existing)
                    if items_before.iter().any(|item| item.id == existing.stack_item_id) =>
                {
                    Some(existing.stack_item_id.clone())
                }
                _ => items_before
                    .iter()
                    .find(|item| {
                        item.merged_into.is_none()
                            && !item.confirmed
                            && item.source == "detected"
                    })
                    .map(|item| item.id.clone()),
            };
            let target = match target {
                Some(id) => id,
                None => {
                    let item = StackItemRow {
                        id: util::new_id(),
                        name: adapter.name().to_string(),
                        vendor: Some(adapter.vendor().to_string()),
                        source: "detected".to_string(),
                        detection_state: detection_state_from_status(status_str),
                        confirmed: false,
                        last_confirmed_at: None,
                        merged_into: None,
                        overlap_group: None,
                        notes: None,
                        created_at: now.clone(),
                        updated_at: now.clone(),
                    };
                    item_inserts.push(item.clone());
                    items_created += 1;
                    item.id
                }
            };
            let upsert = StackDetectionRow {
                id: util::new_id(),
                stack_item_id: target,
                adapter_key: adapter.key().to_string(),
                agent_id,
                detected_status: status_str.to_string(),
                evidence_json: serde_json::to_string(&detection.evidence)?,
                detected_at: now.clone(),
            };
            detection_upserts.push(upsert);
        }

        // Re-derive detection states for every item from the post-refresh
        // detection set (A/B/C; items without detections are `unknown`).
        let mut statuses_by_item: HashMap<String, Vec<&str>> = HashMap::new();
        for row in detections_before.values() {
            statuses_by_item
                .entry(row.stack_item_id.clone())
                .or_default()
                .push(row.detected_status.as_str());
        }
        for row in &detection_upserts {
            statuses_by_item
                .entry(row.stack_item_id.clone())
                .or_default()
                .push(row.detected_status.as_str());
        }
        let mut state_updates: Vec<(String, String)> = Vec::new();
        let mut seen: std::collections::BTreeSet<String> = Default::default();
        for item in items_before.iter().chain(item_inserts.iter()) {
            if !seen.insert(item.id.clone()) {
                continue;
            }
            let state = items_before
                .iter()
                .find(|candidate| candidate.id == item.id)
                .map(|row| row.detection_state.clone())
                .unwrap_or_else(|| item.detection_state.clone());
            let derived = derive_detection_state(
                statuses_by_item.get(&item.id).map(|v| v.as_slice()),
            );
            if derived != state {
                state_updates.push((item.id.clone(), derived));
            }
        }

        let plan = StackRefreshPlan {
            item_inserts,
            detection_upserts,
            state_updates,
        };
        self.db.apply_stack_refresh(&plan)?;

        let items_attached = detections_total - items_created;
        self.audit_stack(
            "stack.refresh",
            serde_json::json!({
                "detections_total": detections_total,
                "items_created": items_created,
                "items_attached": items_attached,
            }),
        )?;
        Ok(StackRefreshReport {
            detections_total,
            items_created,
            items_attached,
            ran_at: now,
        })
    }

    /// Create a manual stack item or rename/annotate an existing one.
    /// `source` and `detection_state` are system-owned and never user-set.
    pub fn stack_upsert_item(&self, request: StackItemUpsert) -> Result<StackItemView> {
        let name = request.name.trim();
        if name.is_empty() {
            return Err(Error::invalid_input("stack item name must not be empty"));
        }
        match request.id.as_deref() {
            None => {
                let _guard = self
                    .write_lock
                    .lock()
                    .map_err(|_| Error::msg("runtime lock poisoned"))?;
                let _runtime = self.runtime_guard()?;
                let now = util::now();
                let row = StackItemRow {
                    id: util::new_id(),
                    name: name.to_string(),
                    vendor: request.vendor.clone(),
                    source: "manual".to_string(),
                    detection_state: crate::model::DETECTION_STATE_UNKNOWN.to_string(),
                    confirmed: false,
                    last_confirmed_at: None,
                    merged_into: None,
                    overlap_group: request.overlap_group.clone(),
                    notes: request.notes.clone(),
                    created_at: now.clone(),
                    updated_at: now.clone(),
                };
                self.db.insert_stack_item(&row)?;
                self.audit_stack(
                    "stack.item.upsert",
                    serde_json::json!({"action": "created", "id": row.id, "name": name}),
                )?;
                Ok(Self::stack_item_view(&row, 0, 0))
            }
            Some(id) => {
                let existing = self
                    .db
                    .get_stack_item(id)?
                    .ok_or_else(|| Error::not_found(format!("stack item {id} does not exist")))?;
                let _guard = self
                    .write_lock
                    .lock()
                    .map_err(|_| Error::msg("runtime lock poisoned"))?;
                let _runtime = self.runtime_guard()?;
                self.db.update_stack_item_fields(
                    id,
                    name,
                    request.vendor.as_deref(),
                    request.overlap_group.as_deref(),
                    request.notes.as_deref(),
                )?;
                self.audit_stack(
                    "stack.item.upsert",
                    serde_json::json!({"action": "updated", "id": id, "name": name}),
                )?;
                let updated = self
                    .db
                    .get_stack_item(id)?
                    .unwrap_or(existing);
                let detections = self.db.list_stack_detections_for_item(id)?.len() as i64;
                let subscriptions = self.db.count_subscriptions_for_item(id)?;
                Ok(Self::stack_item_view(&updated, detections, subscriptions))
            }
        }
    }

    /// Mark a stack item as user-confirmed. Idempotent.
    pub fn stack_confirm_item(&self, id: &str) -> Result<StackItemView> {
        let existing = self
            .db
            .get_stack_item(id)?
            .ok_or_else(|| Error::not_found(format!("stack item {id} does not exist")))?;
        if existing.confirmed {
            let detections = self.db.list_stack_detections_for_item(id)?.len() as i64;
            let subscriptions = self.db.count_subscriptions_for_item(id)?;
            return Ok(Self::stack_item_view(&existing, detections, subscriptions));
        }
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| Error::msg("runtime lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        let now = util::now();
        self.db.set_stack_item_confirmed(id, &now)?;
        self.audit_stack(
            "stack.item.confirm",
            serde_json::json!({"id": id}),
        )?;
        let updated = self
            .db
            .get_stack_item(id)?
            .unwrap_or(existing);
        let detections = self.db.list_stack_detections_for_item(id)?.len() as i64;
        let subscriptions = self.db.count_subscriptions_for_item(id)?;
        Ok(Self::stack_item_view(&updated, detections, subscriptions))
    }

    /// Merge one root item into another root item (G1). Subscription foreign
    /// keys never move: aggregation happens over the merge group at read time
    /// (P0-2). Reversible via `stack_unmerge_item`; illegal structures return
    /// `Error::ResourceConflict`.
    pub fn stack_merge_items(&self, child_id: &str, into_id: &str) -> Result<StackItemView> {
        let child = self
            .db
            .get_stack_item(child_id)?
            .ok_or_else(|| {
                Error::not_found(format!("merge source stack item {child_id} does not exist"))
            })?;
        let target = self
            .db
            .get_stack_item(into_id)?
            .ok_or_else(|| {
                Error::not_found(format!("merge target stack item {into_id} does not exist"))
            })?;
        if child_id == into_id {
            return Err(Error::resource_conflict(
                "cannot merge a stack item into itself",
            ));
        }
        if target.merged_into.is_some() {
            return Err(Error::resource_conflict(format!(
                "merge target {} is already merged into {}; merge targets must be root items",
                into_id,
                target.merged_into.unwrap_or_default()
            )));
        }
        if child.merged_into.is_some() {
            return Err(Error::resource_conflict(format!(
                "stack item {child_id} is already merged into {}; unmerge it first",
                child.merged_into.unwrap_or_default()
            )));
        }
        let child_children = self.db.count_stack_item_children(child_id)?;
        if child_children > 0 {
            return Err(Error::resource_conflict(format!(
                "stack item {child_id} already has {child_children} merged item(s); unmerge them first (merge depth is capped at one level)"
            )));
        }
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| Error::msg("runtime lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        self.db.set_stack_item_merged_into(child_id, Some(into_id))?;
        self.audit_stack(
            "stack.merge",
            serde_json::json!({"child_id": child_id, "into_id": into_id}),
        )?;
        let detections = self.db.list_stack_detections_for_item(child_id)?.len() as i64;
        let subscriptions = self.db.count_subscriptions_for_item(child_id)?;
        // Return the post-merge row: the pre-merge `child` copy still has the
        // old `merged_into` value and would publish stale data to GUI/CLI.
        let updated = self.db.get_stack_item(child_id)?.unwrap_or(child);
        Ok(Self::stack_item_view(&updated, detections, subscriptions))
    }

    /// Undo a merge. Idempotent: unmerging a root item returns it unchanged.
    /// Subscription foreign keys are untouched (they never moved).
    pub fn stack_unmerge_item(&self, id: &str) -> Result<StackItemView> {
        let existing = self
            .db
            .get_stack_item(id)?
            .ok_or_else(|| Error::not_found(format!("stack item {id} does not exist")))?;
        if existing.merged_into.is_none() {
            let detections = self.db.list_stack_detections_for_item(id)?.len() as i64;
            let subscriptions = self.db.count_subscriptions_for_item(id)?;
            return Ok(Self::stack_item_view(&existing, detections, subscriptions));
        }
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| Error::msg("runtime lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        self.db.set_stack_item_merged_into(id, None)?;
        self.audit_stack(
            "stack.unmerge",
            serde_json::json!({"id": id, "previous_target": existing.merged_into.clone()}),
        )?;
        let updated = self
            .db
            .get_stack_item(id)?
            .unwrap_or(existing);
        let detections = self.db.list_stack_detections_for_item(id)?.len() as i64;
        let subscriptions = self.db.count_subscriptions_for_item(id)?;
        Ok(Self::stack_item_view(&updated, detections, subscriptions))
    }

    /// Delete a stack item. Blocked while it holds subscription records (any
    /// status) or merged children (P0-4, G1); detections cascade away.
    pub fn stack_delete_item(&self, id: &str) -> Result<()> {
        let existing = self
            .db
            .get_stack_item(id)?
            .ok_or_else(|| Error::not_found(format!("stack item {id} does not exist")))?;
        let subscription_count = self.db.count_subscriptions_for_item(id)?;
        if subscription_count > 0 {
            return Err(Error::resource_conflict(format!(
                "stack item {id} still holds {subscription_count} subscription record(s); delete or move them first"
            )));
        }
        let children = self.db.count_stack_item_children(id)?;
        if children > 0 {
            return Err(Error::resource_conflict(format!(
                "stack item {id} has {children} merged item(s); unmerge them first"
            )));
        }
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| Error::msg("runtime lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        self.db.delete_stack_item(id)?;
        self.audit_stack(
            "stack.item.delete",
            serde_json::json!({"id": id, "name": existing.name}),
        )?;
        Ok(())
    }

    /// Create or update one subscription record (D-1: direct execution).
    /// Validation is fail-closed: unknown facts stay null, amounts must be
    /// positive JSON-safe integers with a known currency, and the amount's
    /// annual equivalent must itself be JSON-safe (G2 output guard at input).
    pub fn subscription_upsert(&self, request: SubscriptionUpsert) -> Result<SubscriptionView> {
        let product_name = request.product_name.trim();
        if product_name.is_empty() {
            return Err(Error::invalid_input(
                "subscription product_name must not be empty",
            ));
        }
        if !crate::model::BILLING_TYPES.contains(&request.billing_type.as_str()) {
            return Err(Error::invalid_input(format!(
                "billing_type {:?} must be one of {:?}",
                request.billing_type,
                crate::model::BILLING_TYPES
            )));
        }
        let status = request.status.clone().unwrap_or_else(|| "active".to_string());
        if !crate::model::SUBSCRIPTION_STATUSES.contains(&status.as_str()) {
            return Err(Error::invalid_input(format!(
                "status {:?} must be one of {:?}",
                status,
                crate::model::SUBSCRIPTION_STATUSES
            )));
        }
        if let Some(amount) = request.amount_minor {
            money::validate_amount_minor(amount)?;
            let currency = request
                .currency
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .ok_or_else(|| {
                    Error::invalid_input(
                        "currency is required when amount_minor is provided; missing amounts stay null instead of zero",
                    )
                })?;
            money::validate_currency(currency)?;
        }
        if let Some(period) = request.billing_period.as_deref() {
            if !crate::model::BILLING_PERIODS.contains(&period) {
                return Err(Error::invalid_input(format!(
                    "billing_period {:?} must be one of {:?}",
                    period,
                    crate::model::BILLING_PERIODS
                )));
            }
        }
        for (field, date) in [("started_on", &request.started_on), ("renews_on", &request.renews_on)] {
            if let Some(value) = date {
                if crate::util::parse_iso_date(value).is_none() {
                    return Err(Error::invalid_input(format!(
                        "{field} must be an ISO date (YYYY-MM-DD), got {value:?}"
                    )));
                }
            }
        }
        // G2 input guard: the amount's own annual equivalent must be
        // representable, or later folding would leave the JSON safe range.
        if let Some(amount) = request.amount_minor {
            if let Some(period) = request
                .billing_period
                .as_deref()
                .and_then(money::BillingPeriod::parse)
            {
                money::annual_equivalent(amount, period)?;
            }
        }
        // The stack item must exist and must not be a merged child.
        let item = self
            .db
            .get_stack_item(&request.stack_item_id)?
            .ok_or_else(|| {
                Error::not_found(format!(
                    "stack item {} does not exist",
                    request.stack_item_id
                ))
            })?;
        if item.merged_into.is_some() {
            return Err(Error::resource_conflict(format!(
                "stack item {} is merged into {}; register the subscription on the target item",
                item.id,
                item.merged_into.unwrap_or_default()
            )));
        }

        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| Error::msg("runtime lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        let now = util::now();
        let action;
        let view = match request.id.as_deref() {
            None => {
                action = "created";
                let row = SubscriptionRow {
                    id: util::new_id(),
                    stack_item_id: request.stack_item_id.clone(),
                    product_name: product_name.to_string(),
                    vendor: request.vendor.clone(),
                    plan_name: request.plan_name.clone(),
                    billing_type: request.billing_type.clone(),
                    amount_minor: request.amount_minor,
                    currency: request.currency.clone(),
                    billing_period: request.billing_period.clone(),
                    started_on: request.started_on.clone(),
                    renews_on: request.renews_on.clone(),
                    status,
                    notes: request.notes.clone(),
                    info_source: request.info_source.clone(),
                    last_confirmed_at: Some(now.clone()),
                    superseded_by: None,
                    created_at: now.clone(),
                    updated_at: now.clone(),
                };
                self.db.insert_subscription(&row)?;
                Self::subscription_view(row)
            }
            Some(id) => {
                action = "updated";
                let existing = self
                    .db
                    .get_subscription(id)?
                    .ok_or_else(|| {
                        Error::not_found(format!("subscription {id} does not exist"))
                    })?;
                let row = SubscriptionRow {
                    id: existing.id.clone(),
                    stack_item_id: request.stack_item_id.clone(),
                    product_name: product_name.to_string(),
                    vendor: request.vendor.clone(),
                    plan_name: request.plan_name.clone(),
                    billing_type: request.billing_type.clone(),
                    amount_minor: request.amount_minor,
                    currency: request.currency.clone(),
                    billing_period: request.billing_period.clone(),
                    started_on: request.started_on.clone(),
                    renews_on: request.renews_on.clone(),
                    status,
                    notes: request.notes.clone(),
                    info_source: request.info_source.clone(),
                    last_confirmed_at: Some(now.clone()),
                    superseded_by: existing.superseded_by.clone(),
                    created_at: existing.created_at.clone(),
                    updated_at: now.clone(),
                };
                self.db.update_subscription(&row)?;
                Self::subscription_view(row)
            }
        };
        self.audit_stack(
            "subscription.upsert",
            serde_json::json!({
                "action": action,
                "id": view.id,
                "stack_item_id": view.stack_item_id,
                "billing_type": view.billing_type,
                "amount_known": view.amount_minor.is_some(),
                "currency": view.currency,
                "status": view.status,
            }),
        )?;
        Ok(view)
    }

    /// Delete one subscription record.
    pub fn subscription_delete(&self, id: &str) -> Result<()> {
        let existing = self
            .db
            .get_subscription(id)?
            .ok_or_else(|| Error::not_found(format!("subscription {id} does not exist")))?;
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| Error::msg("runtime lock poisoned"))?;
        let _runtime = self.runtime_guard()?;
        self.db.delete_subscription(id)?;
        self.audit_stack(
            "subscription.delete",
            serde_json::json!({"id": id, "stack_item_id": existing.stack_item_id}),
        )?;
        Ok(())
    }

    /// Read the newest audit events (D-1 trail), newest first. Read-only.
    pub fn stack_audit_events(&self, limit: usize) -> Result<Vec<crate::db::AuditEventRow>> {
        self.db.list_audit_events(limit)
    }

}

fn detection_state_from_status(status: &str) -> String {
    match status {
        "installed" | "verification_required" => crate::model::DETECTION_STATE_INSTALLED.to_string(),
        "not_installed" => crate::model::DETECTION_STATE_NOT_INSTALLED.to_string(),
        // No strong evidence (unsupported, error, or nothing at all).
        _ => crate::model::DETECTION_STATE_UNKNOWN.to_string(),
    }
}

/// Rules A/B/C (frozen): any installed-classified detection wins, then
/// not_installed, else unknown. Detections without a positive install signal
/// (unsupported/error) contribute `unknown`.
fn derive_detection_state(statuses: Option<&[&str]>) -> String {
    let statuses = statuses.unwrap_or(&[]);
    if statuses
        .iter()
        .any(|s| *s == "installed" || *s == "verification_required")
    {
        return crate::model::DETECTION_STATE_INSTALLED.to_string();
    }
    if statuses.contains(&"not_installed") {
        return crate::model::DETECTION_STATE_NOT_INSTALLED.to_string();
    }
    crate::model::DETECTION_STATE_UNKNOWN.to_string()
}

/// Recursively fold the user's home directory prefix in every JSON string
/// value (diagnostics export only).
fn fold_home_paths(value: &mut serde_json::Value, home: &str) {
    match value {
        serde_json::Value::String(text) => {
            *text = crate::redact::fold_home(text, home);
        }
        serde_json::Value::Array(items) => {
            for item in items {
                fold_home_paths(item, home);
            }
        }
        serde_json::Value::Object(map) => {
            for (_key, item) in map.iter_mut() {
                fold_home_paths(item, home);
            }
        }
        _ => {}
    }
}

fn profile_view(row: ProfileRow) -> ProfileView {
    ProfileView {
        id: row.id,
        name: row.name,
        description: row.description,
        is_builtin: row.is_builtin,
        items: row
            .items
            .into_iter()
            .map(|item| ProfileItemView {
                capability_id: item.capability_id,
                kind: CapabilityKind::parse(&item.kind),
                name: item.name,
                description: item.description,
                enabled: item.enabled,
                target_agent_keys: item.target_agent_keys,
            })
            .collect(),
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

/// A directory may be created when its nearest existing ancestor is writable.
fn writable_ancestor(path: &Path) -> bool {
    let mut current = path;
    while let Some(parent) = current.parent() {
        if parent.is_dir() {
            return util::is_writable_dir(parent);
        }
        current = parent;
    }
    false
}

fn plan_summary(items: &[PlanItem]) -> PlanSummary {
    PlanSummary {
        create: items.iter().filter(|item| item.action == PlanAction::Create).count(),
        replace: items.iter().filter(|item| item.action == PlanAction::Replace).count(),
        remove: items.iter().filter(|item| item.action == PlanAction::Remove).count(),
        noop: items.iter().filter(|item| item.action == PlanAction::Noop).count(),
        conflict: items.iter().filter(|item| item.action == PlanAction::Conflict).count(),
        blocked: items.iter().filter(|item| item.action == PlanAction::Blocked).count(),
    }
}

/// Errors that still allow the UI to continue should be returned as strings at
/// the command boundary; this helper keeps serde of error values consistent.
pub fn error_json(error: &Error) -> serde_json::Value {
    serde_json::json!({ "message": error.to_string() })
}

#[allow(dead_code)]
fn unused_btreemap(_: BTreeMap<String, String>) {}

/// Constant-time byte comparison for stored approval-token hashes.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Remove `-wal` / `-shm` files next to a database after its connection has
/// been closed. Used by backup restore so a stale WAL cannot be replayed over
/// the restored snapshot.
fn remove_sqlite_sidecars(db_path: &Path) {
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{}", db_path.to_string_lossy(), suffix));
        let _ = fs::remove_file(sidecar);
    }
}
