//! Rules persisted by older clients must never expand an unreadable filter
//! into the whole library. Keep a broken collection editable and isolated.
use anyhow::{ensure, Context, Result};
use serde_json::Value;

use super::{AssetQuery, Core};

fn check_fields(rules: &Value) -> Result<()> {
    let fields = rules
        .as_object()
        .context("E_INVALID: 智能精选集需要筛选条件对象。")?;
    for name in fields.keys() {
        ensure!(
            matches!(
                name.as_str(),
                "query"
                    | "rating"
                    | "rating_max"
                    | "format"
                    | "sort_by"
                    | "sort_direction"
                    | "flag"
                    | "color_label"
                    | "keyword"
                    | "import_batch_id"
                    | "camera"
                    | "lens"
                    | "captured_from"
                    | "captured_to"
                    | "folder"
                    | "focal_min"
                    | "focal_max"
                    | "iso_min"
                    | "iso_max"
            ),
            "E_INVALID: 智能精选集包含未知条件，或指定了图片库、精选集或分页范围。"
        );
    }
    Ok(())
}

pub(crate) fn parse_stored_smart_rules(raw: Option<&str>) -> Result<Value> {
    let rules: Value =
        serde_json::from_str(raw.context("E_INVALID: 智能精选集缺少筛选条件，请编辑后重试。")?)
            .context("E_INVALID: 无法解析智能精选集，请编辑后重试。")?;
    check_fields(&rules)?;
    Ok(rules)
}

impl Core {
    pub(super) fn validate_smart_rules(&self, rules: &Value, library_id: &str) -> Result<String> {
        check_fields(rules)?;
        let mut query: AssetQuery = serde_json::from_value(rules.clone())
            .context("E_INVALID: 智能精选集的筛选条件类型错误。")?;
        query.library_id = Some(library_id.to_owned());
        self.query_parts(&query)?;
        Ok(serde_json::to_string(rules)?)
    }
}
