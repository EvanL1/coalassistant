//! 按实际入配批次计算反射率标准差，并沿所有求解入口复核。
#![allow(clippy::unwrap_used, clippy::float_cmp)]
use blend_kit::*;
use serde_json::{json, Value};

fn coal(name: &str, price: f64, mean: f64, sd: f64) -> Value {
    json!({"name":name,"fob":price,"frt":0,"props":{"rran":mean,"petro_sd":sd,"rmax":3.1,"petro":0.01,"A":10}})
}

fn hard(limit: f64) -> Value {
    json!({"indicator":"petro","direction":"Upper","max":limit})
}

fn request(coals: Vec<Value>, spec: Value) -> Value {
    json!({"coals":coals,"specs":[spec],"truncate_decimal":false})
}

fn run(req: &Value) -> BlendResult {
    serde_json::from_str(&solve_json(&req.to_string())).unwrap()
}

fn petro(result: &BlendResult) -> &IndicatorCheck {
    result
        .indicator_check
        .iter()
        .find(|c| c.indicator == "petro")
        .unwrap()
}

#[test]
fn fixed_uses_within_and_between_variance_and_only_positive_components() {
    let mut unknown = coal("未测", 2000., 8., 2.);
    unknown["props"].as_object_mut().unwrap().remove("rran");
    let mut req = request(
        vec![
            coal("甲", 1000., 0.8, 0.1),
            coal("乙", 1200., 1.6, 0.2),
            unknown,
        ],
        hard(0.3),
    );
    req["fixed_ratios"] = json!({"甲":1,"乙":3,"未测":0});
    let result = run(&req);
    assert!(result.ok);
    let row = petro(&result);
    let expected = (0.25_f64 * (0.1_f64.powi(2) + 0.6_f64.powi(2))
        + 0.75 * (0.2_f64.powi(2) + 0.2_f64.powi(2)))
    .sqrt();
    assert!((row.evaluated_value.unwrap() - expected).abs() < 1e-12);
    assert_eq!(row.method, EvaluationMethod::ReflectanceDistribution);
    assert_eq!(row.status, EvaluationStatus::Fail);
    req["fixed_ratios"]["未测"] = json!(1e-7);
    let with_unknown = run(&req);
    assert!(with_unknown.ok && with_unknown.recipe["未测"] > 0.0);
    assert!(petro(&with_unknown).evaluated_value.is_none());
    assert_eq!(petro(&with_unknown).status, EvaluationStatus::Unverified);
    assert_eq!(with_unknown.quality_status, QualityStatus::NeedsReview);
}

#[test]
fn cheap_unknown_is_kept_and_unknown_candidates_do_not_mask_measured_failures() {
    let mut missing = coal("缺标准差", 950., 1.4, 0.3);
    missing["props"].as_object_mut().unwrap().remove("petro_sd");
    let mut req = request(vec![missing, coal("实测", 1000., 1.1, 0.1)], hard(0.16));
    let result = run(&req);
    assert!(result.ok && result.recipe["缺标准差"] > 0.99);
    assert_eq!(petro(&result).method, EvaluationMethod::Unavailable);
    req["coals"][0]["fob"] = json!(2000);
    let result = run(&req);
    assert!(result.ok && !result.recipe.contains_key("缺标准差"));
    assert!((petro(&result).evaluated_value.unwrap() - 0.1).abs() < 1e-12);
    req["min_ratios"] = json!({"缺标准差":1e-7});
    let tiny_floor = run(&req);
    assert!(tiny_floor.ok && tiny_floor.recipe["缺标准差"] > 0.0);
    assert!(petro(&tiny_floor).evaluated_value.is_none());
}

#[test]
fn search_finds_low_sigma_alternative_and_replays_whole_shovels() {
    // 便宜低灰甲和便宜高灰乙在灰分界附近混合时煤阶分散；丙等灰、更贵、与甲同煤阶。
    let mut a = coal("甲", 1000., 0.8, 0.06);
    a["props"]["A"] = json!(12);
    let mut b = coal("乙", 1100., 1.6, 0.06);
    b["props"]["A"] = json!(8);
    let mut c = coal("丙", 1120., 0.8, 0.06);
    c["props"]["A"] = json!(8);
    let mut req = request(vec![a, b, c], hard(0.14));
    req["specs"].as_array_mut().unwrap().push(json!({"indicator":"A","direction":"Upper","max":10,"enforcement":"Priced","penalty":{"reject":10.1,"tiers":[{"rate":800,"width":null}]}}));
    for whole in [false, true] {
        if whole {
            req["total_quantity"] = json!(300);
            req["shovel_tons"] = json!(3);
        }
        let result = run(&req);
        assert!(result.ok, "{:?}", result.reason);
        assert!(result.recipe["丙"] > 0.4);
        let value = petro(&result).evaluated_value.unwrap();
        assert!((0.06..=0.140001).contains(&value));
        assert_eq!(petro(&result).status, EvaluationStatus::Unverified);
        if whole {
            assert!(result.orders.iter().all(|o| o.shovels.is_some()));
        }
        let mut fixed = req.clone();
        fixed["fixed_ratios"] = serde_json::to_value(&result.recipe).unwrap();
        assert!((petro(&run(&fixed)).evaluated_value.unwrap() - value).abs() < 1e-12);
    }
}

#[test]
fn priced_uses_measured_sigma_for_penalty_reject_and_unknown() {
    let priced = json!({"indicator":"petro","direction":"Upper","max":0.1,"enforcement":"Priced","penalty":{"reject":0.25,"tiers":[{"rate":100,"width":null}]}});
    let mut req = request(
        vec![
            coal("便宜", 1000., 1.2, 0.2),
            coal("低标差", 1004., 1.2, 0.08),
        ],
        priced,
    );
    let result = run(&req);
    assert!(result.ok, "{:?}", result.reason);
    assert!(result.cost.unwrap().net_per_ton < 1004.01);
    req["fixed_ratios"] = json!({"便宜":1});
    let fixed = run(&req);
    assert!((petro(&fixed).penalty_per_ton.unwrap() - 10.).abs() < 1e-8);
    req["coals"][0]["props"]["petro_sd"] = json!(0.26);
    assert_eq!(petro(&run(&req)).status, EvaluationStatus::Fail);
    req["coals"][0]["props"]
        .as_object_mut()
        .unwrap()
        .remove("rran");
    let pending = run(&req);
    assert!(petro(&pending).penalty_per_ton.is_none());
    assert!(pending.warnings.iter().any(|w| w.contains("扣款待定")));
}

#[test]
fn complete_pool_rejects_impossible_upper_limit() {
    let req = request(
        vec![coal("甲", 1000., 0.8, 0.2), coal("乙", 1100., 1.6, 0.21)],
        hard(0.1),
    );
    let result = run(&req);
    assert!(!result.ok);
    assert!(!result.undetermined, "{:?}", result.reason);
}

#[test]
fn measured_floors_leave_no_room_for_a_pending_recipe() {
    let mut missing = coal("缺测", 900., 0.9, 0.03);
    missing["props"].as_object_mut().unwrap().remove("rran");
    for floors in [json!({"实测甲":1.0}), json!({"实测甲":0.25,"实测乙":0.75})] {
        let mut req = request(
            vec![
                coal("实测甲", 1000., 1.2, 0.6),
                coal("实测乙", 1100., 1.2, 0.6),
                missing.clone(),
            ],
            hard(0.1),
        );
        req["min_ratios"] = floors;
        let result = run(&req);
        assert!(!result.ok, "{:?}", result.recipe);
        assert_eq!(result.reason.as_deref(), Some("约束冲突, LP 不可行"));
        assert!(!result.undetermined);
    }
}

#[test]
fn proven_zero_from_a_quality_row_is_distinct_from_a_tiny_positive_capacity() {
    let mut missing = coal("缺测", 2000., 1., 0.1);
    missing["props"].as_object_mut().unwrap().remove("petro_sd");
    missing["props"]["A"] = json!(11.0);
    let mut req = request(vec![coal("实测", 1000., 1.2, 0.6), missing], hard(0.1));
    req["specs"]
        .as_array_mut()
        .unwrap()
        .push(json!({"indicator":"A","direction":"Upper","max":10.0}));
    let blocked = run(&req);
    assert_eq!(blocked.reason.as_deref(), Some("约束冲突, LP 不可行"));
    req["specs"].as_array_mut().unwrap().pop();
    req["min_ratios"] = json!({"实测":0.9999999});
    let tiny = run(&req);
    assert_ne!(tiny.reason.as_deref(), Some("约束冲突, LP 不可行"));
    assert!(tiny.ok || tiny.undetermined, "{:?}", tiny.reason);
}

#[test]
fn jointly_binding_contract_rows_can_certify_no_missing_share() {
    let mut low_ash = coal("低灰", 1000., 1.2, 0.6);
    low_ash["props"]["A"] = json!(0);
    low_ash["props"]["S"] = json!(2);
    let mut low_s = coal("低硫", 1000., 1.2, 0.6);
    low_s["props"]["A"] = json!(2);
    low_s["props"]["S"] = json!(0);
    let missing = json!({"name":"未测","fob":1100,"frt":0,"props":{"A":2,"S":2}});
    let mut req = request(vec![low_ash, low_s, missing], hard(0.1));
    for key in ["A", "S"] {
        req["specs"]
            .as_array_mut()
            .unwrap()
            .push(json!({"indicator":key,"direction":"Upper","max":1}));
    }
    assert_eq!(run(&req).reason.as_deref(), Some("约束冲突, LP 不可行"));
    // 换计量尺度后，两个合同行须用 2:1 的权重才能抵消实测煤列。
    req["coals"][0]["props"]["S"] = json!(4);
    req["coals"][2]["props"]["S"] = json!(4);
    req["specs"][2]["max"] = json!(2);
    assert_eq!(run(&req).reason.as_deref(), Some("约束冲突, LP 不可行"));
    // 上限留出一个 ULP 时，正份额确实可能存在；不能把对偶近零当成证书。
    req["specs"][2]["max"] = json!(2.0000000000000004);
    let positive = run(&req);
    assert!(
        positive.ok || positive.undetermined,
        "{:?}",
        positive.reason
    );
}
