//! Workspace navigation service.

use crate::db::DatabaseManager;
use crate::db::entities::{
    FocusHistoryEntity, GroupEntity, OutputEntity, WorkspaceEntity, WorkspaceGroupEntity,
    focus_history, workspace, workspace_group,
};
use crate::error::{Error, Result};
use crate::services::collapse::{self, CollapseRules};
use crate::sway::SwayIpcClient;
use sea_orm::{ActiveModelTrait, IntoActiveModel, ModelTrait, Set};
use sway_groups_config::SwaygConfig;
use tracing::info;

pub struct NavigationService {
    db: DatabaseManager,
    ipc_client: SwayIpcClient,
    collapse: CollapseRules,
}

impl NavigationService {
    pub fn new(db: DatabaseManager, ipc_client: SwayIpcClient) -> Self {
        Self {
            db,
            ipc_client,
            collapse: CollapseRules::default(),
        }
    }

    /// Like [`Self::new`], with the collapse rules of the workspaces bar:
    /// `nav next`/`nav prev` stop once on a fold that is not stepped through.
    pub fn with_config(
        db: DatabaseManager,
        ipc_client: SwayIpcClient,
        config: &SwaygConfig,
    ) -> Self {
        Self {
            db,
            ipc_client,
            collapse: CollapseRules::new(&config.bar.workspaces.collapse),
        }
    }

    // -----------------------------------------------------------------------
    // Visibility queries (batch-loaded, no N+1)
    // -----------------------------------------------------------------------

    /// Returns visible workspace names for a single output.
    pub async fn get_visible_workspaces(&self, output_name: &str) -> Result<Vec<String>> {
        let active_group = OutputEntity::find_by_name(output_name)
            .one(self.db.conn())
            .await?
            .map(|o| o.active_group)
            .unwrap_or(None);

        info!(
            "get_visible_workspaces: output={}, active_group={:?}",
            output_name, active_group
        );

        let sway_workspaces = self.ipc_client.get_workspaces()?;
        let sway_names: Vec<String> = sway_workspaces
            .iter()
            .filter(|w| w.output == output_name)
            .map(|w| w.name.clone())
            .collect();

        crate::db::queries::compute_visible_workspaces(
            self.db.conn(),
            &sway_names,
            active_group.as_deref(),
        )
        .await
    }

    /// Returns visible workspaces across all outputs, filtered by the active
    /// group of the given output.
    pub async fn get_visible_workspaces_all_outputs(
        &self,
        output_name: &str,
    ) -> Result<Vec<String>> {
        let active_group = OutputEntity::find_by_name(output_name)
            .one(self.db.conn())
            .await?
            .map(|o| o.active_group)
            .unwrap_or(None);

        info!(
            "get_visible_workspaces_all_outputs: base_output={}, active_group={:?}",
            output_name, active_group
        );

        let sway_workspaces = self.ipc_client.get_workspaces()?;
        let sway_names: Vec<String> = sway_workspaces.iter().map(|w| w.name.clone()).collect();

        crate::db::queries::compute_visible_workspaces(
            self.db.conn(),
            &sway_names,
            active_group.as_deref(),
        )
        .await
    }

    /// Returns visible workspaces across all outputs (union, deduplicated).
    pub async fn get_visible_workspaces_global(&self) -> Result<Vec<String>> {
        let outputs = self.ipc_client.get_outputs()?;
        let mut all = Vec::new();

        for output in outputs {
            let ws = self.get_visible_workspaces(&output.name).await?;
            all.extend(ws);
        }

        all.sort();
        all.dedup();
        Ok(all)
    }

    // -----------------------------------------------------------------------
    // Navigation
    // -----------------------------------------------------------------------

    pub async fn next_workspace(&self, output: &str, wrap: bool) -> Result<Option<String>> {
        let visible = self.get_visible_workspaces(output).await?;
        let current = self.ipc_client.get_focused_workspace()?;
        info!(
            "nav next: output={}, active_group visible={:?}, current={}, wrap={}",
            output, visible, current.name, wrap
        );

        let next = self.step(&visible, &current.name, wrap, true).await?;
        if let Some(ref target) = next {
            self.navigate_to_workspace(target).await?;
        } else {
            info!("nav next: no next workspace found");
        }
        Ok(next)
    }

    pub async fn next_workspace_all_outputs(
        &self,
        output: &str,
        wrap: bool,
    ) -> Result<Option<String>> {
        let visible = self.get_visible_workspaces_all_outputs(output).await?;
        let current = self.ipc_client.get_focused_workspace()?;
        info!(
            "nav next --all-outputs: base_output={}, visible={:?}, current={}, wrap={}",
            output, visible, current.name, wrap
        );

        let next = self.step(&visible, &current.name, wrap, true).await?;
        if let Some(ref target) = next {
            self.navigate_to_workspace(target).await?;
        } else {
            info!("nav next --all-outputs: no next workspace found");
        }
        Ok(next)
    }

    pub async fn next_workspace_global(&self, wrap: bool) -> Result<Option<String>> {
        let visible = self.get_visible_workspaces_global().await?;
        let current = self.ipc_client.get_focused_workspace()?;
        info!(
            "nav next-on-output: visible={:?}, current={}, wrap={}",
            visible, current.name, wrap
        );

        let next = self.step(&visible, &current.name, wrap, true).await?;
        if let Some(ref target) = next {
            self.navigate_to_workspace(target).await?;
        } else {
            info!("nav next-on-output: no next workspace found");
        }
        Ok(next)
    }

    pub async fn prev_workspace(&self, output: &str, wrap: bool) -> Result<Option<String>> {
        let visible = self.get_visible_workspaces(output).await?;
        let current = self.ipc_client.get_focused_workspace()?;
        info!(
            "nav prev: output={}, visible={:?}, current={}, wrap={}",
            output, visible, current.name, wrap
        );

        let prev = self.step(&visible, &current.name, wrap, false).await?;
        if let Some(ref target) = prev {
            self.navigate_to_workspace(target).await?;
        } else {
            info!("nav prev: no prev workspace found");
        }
        Ok(prev)
    }

    pub async fn prev_workspace_all_outputs(
        &self,
        output: &str,
        wrap: bool,
    ) -> Result<Option<String>> {
        let visible = self.get_visible_workspaces_all_outputs(output).await?;
        let current = self.ipc_client.get_focused_workspace()?;
        info!(
            "nav prev --all-outputs: base_output={}, visible={:?}, current={}, wrap={}",
            output, visible, current.name, wrap
        );

        let prev = self.step(&visible, &current.name, wrap, false).await?;
        if let Some(ref target) = prev {
            self.navigate_to_workspace(target).await?;
        } else {
            info!("nav prev --all-outputs: no prev workspace found");
        }
        Ok(prev)
    }

    pub async fn prev_workspace_global(&self, wrap: bool) -> Result<Option<String>> {
        let visible = self.get_visible_workspaces_global().await?;
        let current = self.ipc_client.get_focused_workspace()?;
        info!(
            "nav prev-on-output: visible={:?}, current={}, wrap={}",
            visible, current.name, wrap
        );

        let prev = self.step(&visible, &current.name, wrap, false).await?;
        if let Some(ref target) = prev {
            self.navigate_to_workspace(target).await?;
        } else {
            info!("nav prev-on-output: no prev workspace found");
        }
        Ok(prev)
    }

    pub async fn go_workspace(&self, workspace: &str) -> Result<()> {
        info!("nav go: workspace={}", workspace);
        self.navigate_to_workspace(workspace).await
    }

    pub async fn focus_workspace(&self, workspace_name: &str) -> Result<()> {
        let sway_name = self.resolve_sway_workspace_name(workspace_name)?;
        let command = format!("workspace \"{}\"", sway_name);
        let results = self.ipc_client.run_command(&command)?;

        if let Some(result) = results.first() {
            if result.success {
                self.record_focus(&sway_name).await?;
                info!("Focused workspace '{}'", sway_name);
                Ok(())
            } else {
                Err(Error::SwayIpc(
                    result
                        .error
                        .clone()
                        .unwrap_or_else(|| "Unknown error".to_string()),
                ))
            }
        } else {
            Err(Error::SwayIpc("Empty response from sway".to_string()))
        }
    }

    /// Move the focused container to a workspace.
    pub async fn move_to_workspace(&self, workspace_name: &str) -> Result<()> {
        self.move_container_to_workspace(workspace_name, None).await
    }

    /// Move a container to a workspace; `con_id` picks a specific one, `None`
    /// the focused one.
    ///
    /// The user's view does not follow in either case: sway saves the focus
    /// before the move and puts it back, and only when the moved container was
    /// itself focused does the focus get reassigned — to the old parent, i.e.
    /// still where the user is (sway 1.12, `cmd_move_container`). Callers that
    /// *want* to follow have to say so, e.g. via `focus_workspace`.
    pub async fn move_container_to_workspace(
        &self,
        workspace_name: &str,
        con_id: Option<i64>,
    ) -> Result<()> {
        let command = match con_id {
            Some(id) => format!(
                "[con_id={}] move container to workspace \"{}\"",
                id, workspace_name
            ),
            None => format!("move container to workspace \"{}\"", workspace_name),
        };
        let results = self.ipc_client.run_command(&command)?;

        if let Some(result) = results.first() {
            if !result.success {
                return Err(Error::SwayIpc(
                    result
                        .error
                        .clone()
                        .unwrap_or_else(|| "Unknown error".to_string()),
                ));
            }
        } else {
            return Err(Error::SwayIpc("Empty response from sway".to_string()));
        }

        self.ensure_workspace_exists_in_db(workspace_name).await?;

        info!("Moved container to workspace '{}'", workspace_name);
        Ok(())
    }

    pub async fn go_back(&self) -> Result<Option<String>> {
        let current = self.ipc_client.get_focused_workspace()?;

        let last = FocusHistoryEntity::find_last_focused(&current.name)
            .one(self.db.conn())
            .await?;

        if let Some(entry) = last {
            self.navigate_to_workspace(&entry.workspace_name).await?;
            return Ok(Some(entry.workspace_name));
        }

        Ok(None)
    }

    pub async fn record_focus(&self, workspace_name: &str) -> Result<()> {
        let now = chrono::Utc::now().naive_utc();

        let active = focus_history::ActiveModel {
            workspace_name: Set(workspace_name.to_string()),
            focused_at: Set(now),
            ..Default::default()
        };
        active.insert(self.db.conn()).await?;

        self.prune_focus_history().await?;
        Ok(())
    }

    pub async fn prune_focus_history(&self) -> Result<u64> {
        let max_age = chrono::Duration::minutes(10);
        let old_entries = FocusHistoryEntity::find_by_max_age(max_age)
            .all(self.db.conn())
            .await?;

        let count = old_entries.len() as u64;
        for entry in old_entries {
            entry.delete(self.db.conn()).await?;
        }

        if count > 0 {
            info!("Pruned {} old focus history entries", count);
        }

        Ok(count)
    }

    // -----------------------------------------------------------------------
    // Private helpers
    // -----------------------------------------------------------------------

    /// The workspace after (`forward`) or before `current` among `visible`,
    /// with the folds that are not stepped through taken as one stop each.
    /// Whether a fold is stepped through can depend on the bar being
    /// expanded right now.
    async fn step(
        &self,
        visible: &[String],
        current: &str,
        wrap: bool,
        forward: bool,
    ) -> Result<Option<String>> {
        let expanded = crate::db::queries::get_bool_setting(
            self.db.conn(),
            crate::db::entities::setting::BAR_EXPANDED,
            false,
        )
        .await?;
        let stops = self.collapse.nav_stops(visible, expanded);
        match collapse::neighbour(&stops, current, wrap, forward) {
            Some(stop) => Ok(Some(self.collapse.target(self.db.conn(), stop).await?)),
            None => Ok(None),
        }
    }

    /// Whether sway currently has a workspace of this name.
    fn workspace_exists_in_sway(&self, workspace_name: &str) -> Result<bool> {
        Ok(self
            .ipc_client
            .get_workspaces()?
            .iter()
            .any(|w| w.name == workspace_name))
    }

    /// Focus a workspace, recording it and keeping the DB in sync.
    ///
    /// A workspace sway does not know yet is *created* by this jump, so it joins
    /// the active group. One that already exists lives where it lives: adopting
    /// it here would pull it into a group it never belonged to — the very thing
    /// jumping to its own group is meant to avoid. Whether such a workspace has
    /// a group at all makes no difference; a group-less one is an orphan for
    /// `repair` or the daemon to adopt, not for a jump.
    async fn navigate_to_workspace(&self, workspace_name: &str) -> Result<()> {
        let sway_name = self.resolve_sway_workspace_name(workspace_name)?;
        let is_new_workspace = !self.workspace_exists_in_sway(&sway_name)?;

        let command = format!("workspace \"{}\"", sway_name);
        let results = self.ipc_client.run_command(&command)?;

        if let Some(result) = results.first() {
            if result.success {
                self.record_focus(&sway_name).await?;
                self.upsert_workspace_in_db(&sway_name).await?;
                if is_new_workspace {
                    self.ensure_workspace_in_active_group(&sway_name).await?;
                }

                info!("Navigated to workspace '{}'", sway_name);
                Ok(())
            } else {
                Err(Error::SwayIpc(
                    result
                        .error
                        .clone()
                        .unwrap_or_else(|| "Unknown error".to_string()),
                ))
            }
        } else {
            Err(Error::SwayIpc("Empty response from sway".to_string()))
        }
    }

    async fn upsert_workspace_in_db(&self, workspace_name: &str) -> Result<()> {
        let sway_workspaces = self.ipc_client.get_workspaces()?;
        let sway_ws = sway_workspaces.iter().find(|w| w.name == workspace_name);

        let now = chrono::Utc::now().naive_utc();

        let existing = WorkspaceEntity::find_by_name(workspace_name)
            .one(self.db.conn())
            .await?;

        match existing {
            Some(ws) => {
                let mut active = ws.into_active_model();
                if let Some(sway_ws) = sway_ws {
                    active.output = Set(Some(sway_ws.output.clone()));
                }
                active.updated_at = Set(Some(now));
                active.update(self.db.conn()).await?;
            }
            None => {
                if let Some(sway_ws) = sway_ws {
                    let active = workspace::ActiveModel {
                        name: Set(sway_ws.name.clone()),
                        number: Set(sway_ws.num.map(|n| n as i32)),
                        output: Set(Some(sway_ws.output.clone())),
                        is_global: Set(false),
                        created_at: Set(Some(now)),
                        updated_at: Set(Some(now)),
                        ..Default::default()
                    };
                    active.insert(self.db.conn()).await?;
                    info!(
                        "Created workspace '{}' in DB (from navigate)",
                        workspace_name
                    );
                }
            }
        }
        Ok(())
    }

    async fn ensure_workspace_in_active_group(&self, workspace_name: &str) -> Result<()> {
        let ws = match WorkspaceEntity::find_by_name(workspace_name)
            .one(self.db.conn())
            .await?
        {
            Some(ws) => ws,
            None => return Ok(()),
        };

        // A global workspace is visible in every group; filing it into one
        // would quietly turn it into a member of the active group.
        if ws.is_global {
            return Ok(());
        }

        let output_name = self
            .ipc_client
            .get_primary_output()
            .unwrap_or_else(|_| String::new());
        let active_group = OutputEntity::find_by_name(&output_name)
            .one(self.db.conn())
            .await?
            .map(|o| o.active_group)
            .unwrap_or(None);

        // Batch check: load memberships + group names
        let memberships = WorkspaceGroupEntity::find_by_workspace(ws.id)
            .all(self.db.conn())
            .await?;
        let group_ids: Vec<i32> = memberships.iter().map(|m| m.group_id).collect();
        let group_name_map =
            crate::db::queries::load_group_names_by_ids(self.db.conn(), &group_ids).await?;

        let in_group = group_name_map
            .values()
            .any(|n| active_group.as_deref() == Some(n.as_str()));

        if !in_group
            && let Some(ref ag) = active_group
            && let Some(group) = GroupEntity::find_by_name(ag).one(self.db.conn()).await?
        {
            let now = chrono::Utc::now().naive_utc();
            let membership = workspace_group::ActiveModel {
                workspace_id: Set(ws.id),
                group_id: Set(group.id),
                created_at: Set(Some(now)),
                ..Default::default()
            };
            membership.insert(self.db.conn()).await?;
            info!(
                "Added workspace '{}' to active group '{}'",
                workspace_name, ag
            );
        }
        Ok(())
    }

    async fn ensure_workspace_exists_in_db(&self, workspace_name: &str) -> Result<()> {
        if WorkspaceEntity::find_by_name(workspace_name)
            .one(self.db.conn())
            .await?
            .is_some()
        {
            return Ok(());
        }

        let sway_workspaces = self.ipc_client.get_workspaces()?;
        let sway_ws = sway_workspaces.iter().find(|w| w.name == workspace_name);

        let now = chrono::Utc::now().naive_utc();

        if let Some(sway_ws) = sway_ws {
            let active = workspace::ActiveModel {
                name: Set(sway_ws.name.clone()),
                number: Set(sway_ws.num.map(|n| n as i32)),
                output: Set(Some(sway_ws.output.clone())),
                is_global: Set(false),
                created_at: Set(Some(now)),
                updated_at: Set(Some(now)),
                ..Default::default()
            };
            let ws = active.insert(self.db.conn()).await?;
            info!(
                "Created workspace '{}' in DB (from container move)",
                workspace_name
            );

            let output_name = self
                .ipc_client
                .get_primary_output()
                .unwrap_or_else(|_| String::new());
            let active_group = OutputEntity::find_by_name(&output_name)
                .one(self.db.conn())
                .await?
                .map(|o| o.active_group)
                .unwrap_or(None);

            if let Some(ref ag) = active_group
                && let Some(group) = GroupEntity::find_by_name(ag).one(self.db.conn()).await?
            {
                let membership = workspace_group::ActiveModel {
                    workspace_id: Set(ws.id),
                    group_id: Set(group.id),
                    created_at: Set(Some(now)),
                    ..Default::default()
                };
                membership.insert(self.db.conn()).await?;
                info!(
                    "Added workspace '{}' to active group '{}'",
                    workspace_name, ag
                );
            }
        }

        Ok(())
    }

    fn resolve_sway_workspace_name(&self, workspace_name: &str) -> Result<String> {
        let sway_workspaces = self.ipc_client.get_workspaces()?;
        for ws in &sway_workspaces {
            if ws.name == workspace_name {
                return Ok(ws.name.clone());
            }
        }
        Ok(workspace_name.to_string())
    }
}
