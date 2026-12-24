use std::collections::BTreeMap;

pub(super) const UNAVAILABLE: &str = "Model unavailable";

pub(super) fn reconcile_tool_models(
    rows: Option<&BTreeMap<String, u64>>,
    target: u128,
) -> (Option<&BTreeMap<String, u64>>, u128) {
    let attributed: u128 = rows
        .into_iter()
        .flat_map(|rows| rows.values())
        .copied()
        .map(u128::from)
        .sum();
    if attributed <= target {
        (rows, target - attributed)
    } else {
        // A scanner update can lead the daily totals. Keep the full amount
        // visible without scaling parts from a different snapshot.
        (None, target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_and_out_of_sync_totals_do_not_get_model_labels() {
        let rows = [("gpt-5.4".into(), 100)].into();
        assert_eq!(reconcile_tool_models(Some(&rows), 150), (Some(&rows), 50));
        assert_eq!(reconcile_tool_models(Some(&rows), 90), (None, 90));
        assert_eq!(reconcile_tool_models(None, 90), (None, 90));
    }
}
