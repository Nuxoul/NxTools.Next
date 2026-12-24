//! Logical active-history budget. Physical reclamation stays with retention cleanup.
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::{ClipboardHistory, ClipboardHistoryError};

#[derive(Debug)]
pub struct ClipboardCapacityPreview {
    pub limit_bytes: u64,
    pub used_bytes: u64,
    pub remaining_bytes: u64,
    pub affected: usize,
    revision: String,
    victims: Vec<i64>,
}

impl ClipboardHistory {
    /// Charge an asset to the highest-priority live reference, never to every copy.
    pub fn preview_capacity(
        &self,
        asset_root: &Path,
        limit_bytes: u64,
    ) -> Result<ClipboardCapacityPreview, ClipboardHistoryError> {
        let revision = self.mutation_revision()?;
        let mut formats: HashMap<i64, Vec<String>> = HashMap::new();
        let mut format_query = self.connection.prepare(
            "SELECT f.clipboard_item_id, f.data_path FROM clipboard_item_formats f
             JOIN clipboard_items i ON i.id = f.clipboard_item_id
             WHERE i.deleted_at_unix_ms = 0 AND f.data_path != ''",
        )?;
        let mut format_rows = format_query.query([])?;
        while let Some(row) = format_rows.next()? {
            formats.entry(row.get(0)?).or_default().push(row.get(1)?);
        }
        let mut query = self.connection.prepare(
            "SELECT id, is_favorite OR is_pinned AS protected,
                    length(CAST(text AS BLOB)) + CASE WHEN content_type='files'
                        THEN length(CAST(file_paths_json AS BLOB)) ELSE 0 END,
                    image_path, source_process_icon_path
             FROM clipboard_items WHERE deleted_at_unix_ms = 0
             ORDER BY protected DESC, last_used_at_unix_ms DESC, captured_at_unix_ms DESC, id DESC",
        )?;
        let mut seen = HashSet::new();
        let mut used_bytes = 0_u64;
        let mut remaining_bytes = 0_u64;
        let mut victims = Vec::new();
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let protected: bool = row.get(1)?;
            let mut cost = row.get::<_, i64>(2)?.unsigned_abs();
            let image: String = row.get(3)?;
            let icon: String = row.get(4)?;
            for raw in [image, icon]
                .into_iter()
                .chain(formats.remove(&id).into_iter().flatten())
            {
                let path = Path::new(&raw);
                if raw.is_empty() || !path.starts_with(asset_root) || !seen.insert(raw.clone()) {
                    continue;
                }
                if let Ok(meta) = path.metadata()
                    && meta.is_file()
                {
                    cost = cost.saturating_add(meta.len());
                }
            }
            used_bytes = used_bytes.saturating_add(cost);
            // Keep a contiguous newest-first prefix. All references to an asset
            // first encountered past this boundary are older and discarded too.
            if limit_bytes != 0 && !protected && used_bytes > limit_bytes {
                victims.push(id);
            } else {
                remaining_bytes = used_bytes;
            }
        }
        Ok(ClipboardCapacityPreview {
            limit_bytes,
            used_bytes,
            remaining_bytes,
            affected: victims.len(),
            revision,
            victims,
        })
    }

    pub fn capacity_preview_is_current(
        &self,
        plan: &ClipboardCapacityPreview,
    ) -> Result<bool, ClipboardHistoryError> {
        Ok(self.mutation_revision()? == plan.revision)
    }

    pub fn apply_capacity(
        &mut self,
        plan: &ClipboardCapacityPreview,
        now_unix_ms: i64,
    ) -> Result<(), ClipboardHistoryError> {
        if !self.capacity_preview_is_current(plan)? {
            return Err(ClipboardHistoryError::QuerySuperseded);
        }
        if plan.victims.is_empty() {
            return Ok(());
        }
        let tx = self.connection.transaction()?;
        {
            let mut retire = tx.prepare(
                "UPDATE clipboard_items SET deleted_at_unix_ms=?1 WHERE id=?2
                 AND deleted_at_unix_ms=0 AND is_pinned=0 AND is_favorite=0",
            )?;
            for id in &plan.victims {
                if retire.execute(rusqlite::params![now_unix_ms, id])? != 1 {
                    return Err(ClipboardHistoryError::QuerySuperseded);
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
