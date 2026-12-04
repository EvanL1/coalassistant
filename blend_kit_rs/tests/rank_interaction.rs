// 集成测试整体是测试代码: 断言失败本来就要炸, 逐一写 let-else 只会稀释测试意图.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::float_cmp
)]
//! 旧客户端仍可发煤阶交互设置；新合同统一按捣固公式。

use blend_kit::*;

#[test]
fn legacy_k_does_not_change_solve_or_fixed_ratio_results() {
    let request = serde_json::json!({
        "coals": [
            {"name":"甲","props":{"V":19,"G":78,"Y":15,"CSR":68},"fob":1200,"frt":0},
            {"name":"乙","props":{"V":22,"G":85,"Y":22,"CSR":60},"fob":1000,"frt":0}
        ],
        "specs":[{"indicator":"CSR","direction":"Lower","min":67}]
    });
    for fixed in [
        serde_json::Value::Null,
        serde_json::json!({"甲":62,"乙":38}),
    ] {
        let mut legacy = request.clone();
        legacy["fixed_ratios"] = fixed;
        let current = solve_json(&legacy.to_string());
        legacy["rank_interaction"] = serde_json::json!({"k":66});
        assert_eq!(current, solve_json(&legacy.to_string()));
        let result: BlendResult = serde_json::from_str(&current).unwrap();
        assert!(result.ok, "{:?}", result.reason);
        assert!(result.rank_variance.is_none() && result.csr_interaction_penalty.is_none());
    }
}

/// 单煤采购拒收线使用单煤录入值，配方合同使用捣固公式。
#[test]
fn test_purchase_clause_reads_true_coal_csr() {
    let req: BlendRequest = serde_json::from_value(serde_json::json!({
        "coals": [
            {"name": "焦煤", "props": {"S": 0.5, "A": 9, "V": 24, "G": 85, "Y": 16, "petro": 0.1, "CSR": 66, "M": 8}, "fob": 1200, "frt": 0},
            {"name": "瘦煤", "props": {"S": 0.5, "A": 9, "V": 14, "G": 40, "Y": 8, "petro": 0.1, "CSR": 55, "M": 8}, "fob": 700, "frt": 0,
             "purchase_terms": {"clauses": [{"indicator": "CSR", "direction": "Lower", "guarantee": 55,
                                             "penalty": {"reject": 50, "tiers": [{"width": null, "rate": 10}]}}]}},
            {"name": "气煤", "props": {"S": 0.5, "A": 9, "V": 38, "G": 70, "Y": 12, "petro": 0.1, "CSR": 35, "M": 8}, "fob": 600, "frt": 0}
        ],
        "specs": [{"indicator": "CSR", "direction": "Lower", "min": 62, "enforcement": "Hard", "enabled": true}],
        "truncate_decimal": false,
        "rank_interaction": {"k": 66}
    }))
    .unwrap();
    let result = solve(&req);
    assert!(result.ok, "{:?}", result.reason);
    assert!(
        !result.warnings.iter().any(|w| w.contains("剔除")),
        "{:?}",
        result.warnings
    );
    // 瘦煤 CSR 55 = 保证值, 不该有采购扣款.
    assert_eq!(result.cost.as_ref().unwrap().purchase_adjust_per_ton, 0.0);
}
