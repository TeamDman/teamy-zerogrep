use super::ZeroGrepRoute;
use super::zerogrep_completed_query_row::ZeroGrepCompletedQueryRow;
use super::zerogrep_shell_views::format_duration_ms;
use crate::activity::RequestActivityRecord;
use crate::activity::format_compact_bytes;
use crate::activity::format_compact_tokens;
use cloud_terrastodon_ui_shell::reflected_table_row_details::ReflectedTableRowDetails;
use cloud_terrastodon_ui_shell::reflected_value::ReflectedValue;
use cloud_terrastodon_ui_shell::shell_tab_open::ShellTabOpen;
use eframe::egui::ScrollArea;
use eframe::egui::Ui;

/// Expandable row details showing full target summary, cache/compression/cost breakdown,
/// wire metrics, diagnostics, and reflected Rich/JSON inspection of [`RequestActivityRecord`].
#[derive(Debug)]
pub struct ZeroGrepCompletedQueryDetails<'a> {
    records: &'a [RequestActivityRecord],
}

impl<'a> ZeroGrepCompletedQueryDetails<'a> {
    #[must_use]
    pub const fn new(records: &'a [RequestActivityRecord]) -> Self {
        Self { records }
    }

    fn find_record(&self, row: ReflectedValue<'_>) -> Option<&'a RequestActivityRecord> {
        let entry = row.get::<ZeroGrepCompletedQueryRow>()?;
        self.records
            .iter()
            .find(|record| record.request_id == entry.request_id)
    }
}

impl<'a: 'row, 'row> ReflectedTableRowDetails<'row, ShellTabOpen<ZeroGrepRoute>>
    for ZeroGrepCompletedQueryDetails<'a>
{
    fn height(&self, row: ReflectedValue<'row>) -> f32 {
        let has_error = row
            .get::<ZeroGrepCompletedQueryRow>()
            .is_some_and(|query| query.error_reason.is_some());
        if has_error { 132.0 } else { 92.0 }
    }

    fn inspectable_value(&self, row: ReflectedValue<'row>) -> Option<ReflectedValue<'row>> {
        self.find_record(row).map(ReflectedValue::new).or(Some(row))
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        row: ReflectedValue<'row>,
        height: f32,
    ) -> Option<ShellTabOpen<ZeroGrepRoute>> {
        let query = row.get::<ZeroGrepCompletedQueryRow>()?;
        let record = self.find_record(row);
        let mut navigation = None;
        ScrollArea::vertical()
            .id_salt(("completed-query-details", &query.request_id))
            .max_height((height - 8.0).max(52.0))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&query.tool_name);
                    ui.weak(format!("[{} · PID {}]", query.source, query.pid));
                    ui.weak(format_duration_ms(query.duration_ms));
                    if let Some(route) = &query.route {
                        ui.monospace(route);
                    }
                    if let Some(session_id) = &query.session_id {
                        let link = ui.link(session_id);
                        if let Some(open) = ShellTabOpen::from_navigation_response(&link, || {
                            ZeroGrepRoute::Session(session_id.clone())
                        }) {
                            navigation = Some(open);
                        }
                    }
                    if let Some(model) = &query.model {
                        ui.weak(model);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if let Some(read) = query.repo_tokens_read {
                        let cached_text = query
                            .cached_pct
                            .as_deref()
                            .map_or_else(String::new, |pct| format!(" ({pct} cached)"));
                        ui.label(format!(
                            "Repo read: {} tok{cached_text}",
                            format_compact_tokens(read as u64)
                        ));
                    }
                    if let Some(out) = query.compressed_output_tokens {
                        let ratio_text = query
                            .compression
                            .as_deref()
                            .map_or_else(String::new, |ratio| format!(" ({ratio})"));
                        ui.label(format!(
                            "Output: {} tok{ratio_text}",
                            format_compact_tokens(out as u64)
                        ));
                    }
                    if let Some(cost) = &query.cost_usd {
                        ui.label(format!("Cost: {cost}"));
                    }
                    if let Some(rec) = record {
                        if let Some(ttft_ms) = rec.ttft_ms {
                            ui.weak(format!("TTFT {}", format_duration_ms(ttft_ms)));
                        }
                        if rec.chunks_received > 0 || rec.bytes_received > 0 {
                            ui.weak(format!(
                                "{} chunks ({})",
                                rec.chunks_received,
                                format_compact_bytes(rec.bytes_received)
                            ));
                        }
                    }
                });
                if !query.target_summary.is_empty() {
                    ui.label(&query.target_summary);
                }
                if let Some(error_reason) = &query.error_reason {
                    let color = if query.status == "CANCELLED" {
                        ui.visuals().warn_fg_color
                    } else {
                        ui.visuals().error_fg_color
                    };
                    ui.colored_label(color, error_reason);
                }
            });
        navigation
    }
}
