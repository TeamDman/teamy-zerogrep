use super::ZeroGrepRoute;
use super::zerogrep_completed_query_row::ZeroGrepCompletedQueryRow;
use super::zerogrep_shell_views::format_duration_ms;
use crate::daemon::DaemonCompletedQuery;
use cloud_terrastodon_ui_shell::reflected_table_row_details::ReflectedTableRowDetails;
use cloud_terrastodon_ui_shell::reflected_value::ReflectedValue;
use cloud_terrastodon_ui_shell::shell_tab_open::ShellTabOpen;
use eframe::egui::ScrollArea;
use eframe::egui::Ui;

/// Expandable row details showing full target summary, token breakdown, diagnostics,
/// and reflected Rich/JSON inspection of the underlying [`DaemonCompletedQuery`].
#[derive(Debug)]
pub struct ZeroGrepCompletedQueryDetails<'a> {
    queries: &'a [DaemonCompletedQuery],
}

impl<'a> ZeroGrepCompletedQueryDetails<'a> {
    #[must_use]
    pub const fn new(queries: &'a [DaemonCompletedQuery]) -> Self {
        Self { queries }
    }

    fn find_query(&self, row: ReflectedValue<'_>) -> Option<&'a DaemonCompletedQuery> {
        let entry = row.get::<ZeroGrepCompletedQueryRow>()?;
        self.queries.iter().find(|query| query.id == entry.id)
    }
}

impl<'a: 'row, 'row> ReflectedTableRowDetails<'row, ShellTabOpen<ZeroGrepRoute>>
    for ZeroGrepCompletedQueryDetails<'a>
{
    fn height(&self, row: ReflectedValue<'row>) -> f32 {
        let has_diagnostic = row
            .get::<ZeroGrepCompletedQueryRow>()
            .is_some_and(|query| query.diagnostic.is_some());
        if has_diagnostic { 116.0 } else { 76.0 }
    }

    fn inspectable_value(&self, row: ReflectedValue<'row>) -> Option<ReflectedValue<'row>> {
        self.find_query(row).map(ReflectedValue::new).or(Some(row))
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        row: ReflectedValue<'row>,
        height: f32,
    ) -> Option<ShellTabOpen<ZeroGrepRoute>> {
        let query = row.get::<ZeroGrepCompletedQueryRow>()?;
        let mut navigation = None;
        ScrollArea::vertical()
            .id_salt(("completed-query-details", query.id))
            .max_height((height - 8.0).max(52.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("#{} {}", query.id, query.operation));
                    ui.weak(format_duration_ms(query.duration_ms));
                    if let Some(session_id) = &query.session_id {
                        let link = ui.link(session_id);
                        if let Some(open) = ShellTabOpen::from_navigation_response(&link, || {
                            ZeroGrepRoute::Session(session_id.clone())
                        }) {
                            navigation = Some(open);
                        }
                    }
                    if let Some(prompt) = query.prompt_tokens {
                        let cached = query.cached_tokens.unwrap_or(0);
                        let completion = query.completion_tokens.unwrap_or(0);
                        ui.weak(format!(
                            "Tokens: {prompt} prompt ({cached} cached) -> {completion} completion"
                        ));
                    }
                });
                if !query.target_summary.is_empty() {
                    ui.label(&query.target_summary);
                }
                if let Some(diagnostic) = &query.diagnostic {
                    let color = if query.status == "CANCELLED" {
                        ui.visuals().warn_fg_color
                    } else {
                        ui.visuals().error_fg_color
                    };
                    ui.colored_label(color, diagnostic);
                }
            });
        navigation
    }
}
