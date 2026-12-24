use super::ZeroGrepRoute;
use super::zerogrep_session_row::ZeroGrepSessionRow;
use super::zerogrep_shell_views::format_tokens;
use crate::daemon::DaemonSessionOverview;
use cloud_terrastodon_ui_shell::reflected_table_row_details::ReflectedTableRowDetails;
use cloud_terrastodon_ui_shell::reflected_value::ReflectedValue;
use cloud_terrastodon_ui_shell::shell_tab_open::ShellTabOpen;
use eframe::egui::ProgressBar;
use eframe::egui::ScrollArea;
use eframe::egui::Ui;

/// Expandable row details showing cache budget, prefix hash, and root paths for a session.
#[derive(Debug)]
pub struct ZeroGrepSessionRowDetails<'a> {
    sessions: &'a [DaemonSessionOverview],
}

impl<'a> ZeroGrepSessionRowDetails<'a> {
    #[must_use]
    pub const fn new(sessions: &'a [DaemonSessionOverview]) -> Self {
        Self { sessions }
    }

    fn find_session(&self, row: ReflectedValue<'_>) -> Option<&'a DaemonSessionOverview> {
        let entry = row.get::<ZeroGrepSessionRow>()?;
        self.sessions
            .iter()
            .find(|session| session.session_id.as_str() == entry.session_id)
    }
}

impl<'a: 'row, 'row> ReflectedTableRowDetails<'row, ShellTabOpen<ZeroGrepRoute>>
    for ZeroGrepSessionRowDetails<'a>
{
    fn height(&self, row: ReflectedValue<'row>) -> f32 {
        let root_lines = self
            .find_session(row)
            .map_or(0usize, |session| session.roots.len().min(6));
        let root_lines = u16::try_from(root_lines).unwrap_or(6);
        (92.0 + f32::from(root_lines) * 20.0).clamp(112.0, 220.0)
    }

    fn inspectable_value(&self, row: ReflectedValue<'row>) -> Option<ReflectedValue<'row>> {
        self.find_session(row)
            .map(ReflectedValue::new)
            .or(Some(row))
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        row: ReflectedValue<'row>,
        height: f32,
    ) -> Option<ShellTabOpen<ZeroGrepRoute>> {
        let session = self.find_session(row)?;
        let mut navigation = None;
        ScrollArea::vertical()
            .id_salt(("session-details", session.session_id.as_str()))
            .max_height((height - 8.0).max(60.0))
            .show(ui, |ui| {
                let total_tokens = session.base_tokens.saturating_add(session.delta_tokens);
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "token budget ratio only needs f32 precision for a progress bar"
                )]
                let ratio = if session.max_tokens > 0 {
                    (total_tokens as f32 / session.max_tokens as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                ui.add(ProgressBar::new(ratio).text(format!(
                    "{} / {} tokens ({} base + {} delta across {} deltas)",
                    format_tokens(total_tokens as u64),
                    format_tokens(session.max_tokens),
                    format_tokens(session.base_tokens as u64),
                    format_tokens(session.delta_tokens as u64),
                    session.delta_count,
                )));
                ui.horizontal_wrapped(|ui| {
                    let link = ui.link("Open full session view");
                    if let Some(open) = ShellTabOpen::from_navigation_response(&link, || {
                        ZeroGrepRoute::Session(session.session_id.as_str().to_owned())
                    }) {
                        navigation = Some(open);
                    }
                    ui.separator();
                    ui.weak(format!(
                        "Prompt: {} · Cached: {} · Completion: {}",
                        format_tokens(session.prompt_tokens as u64),
                        format_tokens(session.cached_tokens as u64),
                        format_tokens(session.completion_tokens as u64),
                    ));
                });
                if let Some(key) = &session.prompt_cache_key {
                    ui.monospace(format!("prompt_cache_key: {key}"));
                }
                for root in &session.roots {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(&root.alias);
                        ui.weak(format!("{:?}", root.role));
                        ui.monospace(root.path.display().to_string());
                        if !root.exists_on_disk {
                            ui.colored_label(ui.visuals().error_fg_color, "missing on disk");
                        }
                    });
                }
            });
        navigation
    }
}
