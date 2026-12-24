use super::ZeroGrepRoute;
use super::zerogrep_workspace_row::ZeroGrepWorkspaceRow;
use crate::daemon::DaemonWorkspaceSummary;
use cloud_terrastodon_ui_shell::reflected_table_row_details::ReflectedTableRowDetails;
use cloud_terrastodon_ui_shell::reflected_value::ReflectedValue;
use cloud_terrastodon_ui_shell::shell_tab_open::ShellTabOpen;
use eframe::egui::Ui;

/// Expandable row details exposing clickable links to every session using a workspace root.
#[derive(Debug)]
pub struct ZeroGrepWorkspaceRowDetails<'a> {
    workspaces: &'a [DaemonWorkspaceSummary],
}

impl<'a> ZeroGrepWorkspaceRowDetails<'a> {
    #[must_use]
    pub const fn new(workspaces: &'a [DaemonWorkspaceSummary]) -> Self {
        Self { workspaces }
    }
}

impl<'a: 'row, 'row> ReflectedTableRowDetails<'row, ShellTabOpen<ZeroGrepRoute>>
    for ZeroGrepWorkspaceRowDetails<'a>
{
    fn height(&self, _row: ReflectedValue<'row>) -> f32 {
        68.0
    }

    fn inspectable_value(&self, row: ReflectedValue<'row>) -> Option<ReflectedValue<'row>> {
        let entry = row.get::<ZeroGrepWorkspaceRow>()?;
        self.workspaces
            .iter()
            .find(|workspace| workspace.path == entry.path)
            .map(ReflectedValue::new)
            .or(Some(row))
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        row: ReflectedValue<'row>,
        _height: f32,
    ) -> Option<ShellTabOpen<ZeroGrepRoute>> {
        let entry = row.get::<ZeroGrepWorkspaceRow>()?;
        let summary = self
            .workspaces
            .iter()
            .find(|workspace| workspace.path == entry.path)?;
        let mut navigation = None;
        ui.monospace(summary.path.display().to_string());
        ui.horizontal_wrapped(|ui| {
            ui.weak("Sessions:");
            for session_id in &summary.session_ids {
                let link = ui.link(session_id.as_str());
                if let Some(open) = ShellTabOpen::from_navigation_response(&link, || {
                    ZeroGrepRoute::Session(session_id.as_str().to_owned())
                }) {
                    navigation = Some(open);
                }
            }
        });
        navigation
    }
}
