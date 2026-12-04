// 集成测试整体是测试代码: 断言失败本来就要炸, 逐一写 let-else 只会稀释测试意图.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::float_cmp
)]
//! 捣固炼焦 CSR 估算 (ρ=1.0, 不含 MCI 项): 用于求解与验算。

use blend_kit::*;
use std::collections::BTreeMap;

/// 按公式系数手算: M40 = 87.9924, CSR = 68.573.
/// 输入取朋友配方 2:4:3:2 的配合煤实测值 (Vdaf 22.14 / G 87 / Y 20), 实测焦炭 CSR 70.
#[test]
fn test_formula_matches_published_coefficients() {
    let csr = predict::csr_stamp_charging(22.14, 87.0, 20.0, None);
    assert!((csr - 68.573).abs() < 0.01, "得 {csr}");
}

fn coals() -> Vec<Coal> {
    vec![
        coal_from_tuple(
            "荣欣",
            (0.4, 9.7, 24.0, 97.0, 23.0, 0.1, 75.0, 10.0, 2500.0, 0.0),
        ),
        coal_from_tuple(
            "新星",
            (1.6, 10.5, 20.0, 75.0, 17.0, 0.1, 65.0, 10.0, 2100.0, 0.0),
        ),
        coal_from_tuple(
            "北沟",
            (1.8, 8.6, 24.0, 94.0, 22.0, 0.1, 55.0, 10.0, 2200.0, 0.0),
        ),
        coal_from_tuple(
            "浮精",
            (0.8, 12.0, 24.0, 80.0, 20.0, 0.1, 58.0, 12.0, 2000.0, 0.0),
        ),
    ]
}

fn request(coals: Vec<Coal>, fixed: Option<BTreeMap<String, f64>>) -> BlendRequest {
    BlendRequest {
        coals,
        specs: vec![Spec::upper("S", 2.5)],
        total_quantity: None,
        truncate_decimal: false,
        fixed_ratios: fixed,
        rank_interaction: None,
        price_factor: None,
        price_robustness: None,
        shovel_tons: None,
        min_ratios: Default::default(),
    }
}

fn value_of(result: &BlendResult, indicator: &str) -> f64 {
    result
        .indicator_check
        .iter()
        .find(|check| check.indicator == indicator)
        .unwrap()
        .value
}

/// 结果里的估算值必须由同一份结果里展示的挥发/G/Y 算出, 两处数字对得上.
#[test]
fn test_result_carries_estimate_from_its_own_blend_indicators() {
    let fixed: BTreeMap<String, f64> = [("荣欣", 2.0), ("新星", 4.0), ("北沟", 3.0), ("浮精", 2.0)]
        .into_iter()
        .map(|(name, share)| (name.to_string(), share))
        .collect();
    let result = solve(&request(coals(), Some(fixed)));
    assert!(result.ok);
    let expected = predict::csr_stamp_charging(
        value_of(&result, "V"),
        value_of(&result, "G"),
        value_of(&result, "Y"),
        None,
    );
    let got = result.csr_stamp_estimate.expect("挥发/G/Y 齐全时应有估算");
    assert!((got - expected).abs() < 1e-9);
}

/// 合同未约束强度时仍按最低成本配煤，并输出强度估算。
#[test]
fn test_unconstrained_strength_does_not_change_the_optimum() {
    let result = solve(&request(coals(), None));
    assert!(result.ok);
    assert!(result.csr_stamp_estimate.is_some());
    // 只有硫 ≤2.5 一条约束, 最优就是全用最便宜的浮精 (2000). 估算值偏爱高 G/Y 的煤,
    // 它若混进了目标函数, 这里就不会是浮精.
    assert!(
        (result.recipe["浮精"] - 1.0).abs() < 1e-6,
        "{:?}",
        result.recipe
    );
}

#[test]
fn test_no_estimate_when_an_input_is_missing() {
    let mut pool = coals();
    for coal in &mut pool {
        coal.props.remove("Y");
    }
    let result = solve(&request(pool, None));
    assert!(result.ok);
    assert_eq!(result.csr_stamp_estimate, None, "缺 Y 就不编一个数");
}

#[test]
fn test_no_estimate_when_infeasible() {
    let mut req = request(coals(), None);
    req.specs = vec![Spec::upper("S", 0.1)];
    let result = solve(&req);
    assert!(!result.ok);
    assert_eq!(result.csr_stamp_estimate, None);
}

/// MCI 以百分数计 (常见取值 1~8), 所以要乘 100。手算: 分子 5+1.85·1+2.2·0.5+1.6·3+0.83·1+0.9·0.1 = 13.67,
/// Vd = 25×(100−10)/100 = 22.5, 分母 (100−22.5)×(50+0.41·30+2.5·1) = 5022,
/// MCI = 100 × 10 × 13.67 / 5022 = 2.7220.
#[test]
fn test_mineral_catalysis_index_in_percent() {
    let ash = predict::AshComposition {
        fe2o3: 5.0,
        k2o: 1.0,
        na2o: 0.5,
        cao: 3.0,
        mgo: 1.0,
        mno: 0.1,
        sio2: 50.0,
        al2o3: 30.0,
        tio2: 1.0,
    };
    let mci = predict::mineral_catalysis_index(10.0, 25.0, &ash);
    assert!((mci - 2.7220).abs() < 1e-3, "得 {mci}");
}

/// MCI 修正: 相对柳林基准 δ=1.0, 每高 1 扣 5.7。没有灰成分 (None) 时不修正.
#[test]
fn test_mci_term_only_applies_when_given() {
    let base = predict::csr_stamp_charging(22.14, 87.0, 20.0, None);
    let at_baseline = predict::csr_stamp_charging(22.14, 87.0, 20.0, Some(1.0));
    let alkaline = predict::csr_stamp_charging(22.14, 87.0, 20.0, Some(3.0));
    assert!((base - at_baseline).abs() < 1e-12);
    assert!(
        (base - alkaline - 11.4).abs() < 1e-9,
        "MCI 3 应比基准低 11.4"
    );
}

/// 两种高挥发低 G/Y 的气煤: 公式外推出负的 CSR. 不展示荒谬的数, 附一条超出适用范围的警告.
#[test]
fn test_estimate_outside_formula_domain_is_withheld() {
    let pool = vec![
        coal_from_tuple(
            "气煤甲",
            (0.5, 9.0, 42.0, 40.0, 4.0, 0.1, 30.0, 10.0, 1200.0, 0.0),
        ),
        coal_from_tuple(
            "气煤乙",
            (0.6, 9.5, 41.0, 42.0, 5.0, 0.1, 32.0, 10.0, 1250.0, 0.0),
        ),
    ];
    let raw = predict::csr_stamp_charging(42.0, 40.0, 4.0, None);
    assert!(raw < 0.0, "fixture 应落在定义域外: {raw}");
    let result = solve(&request(pool, None));
    assert!(result.ok, "{:?}", result.reason);
    assert_eq!(result.csr_stamp_estimate, None);
    assert!(
        result
            .warnings
            .iter()
            .any(|w| w.contains("捣固") && w.contains("适用范围")),
        "{:?}",
        result.warnings
    );
}

/// 范围内的估算照常给, 不多出警告.
#[test]
fn test_estimate_inside_domain_has_no_warning() {
    let result = solve(&request(coals(), None));
    assert!(result.ok);
    assert!(result.csr_stamp_estimate.is_some());
    assert!(result.warnings.iter().all(|w| !w.contains("捣固")));
}

/// 苏村/背沟实务配比：单煤录入 CSR 加权为 64.96，捣固公式为 68.146。
/// 放入一款更便宜、单煤强度登记很高的弱煤，合同仍须按实际捣固值约束。
#[test]
fn contract_solve_and_replay_use_stamp_strength() {
    let coals = vec![
        coal_from_tuple(
            "苏村",
            (1.2, 9.5, 19.0, 78.0, 15.0, 0.1, 68.0, 6.0, 2015.0, 0.0),
        ),
        coal_from_tuple(
            "背沟",
            (1.3, 12.0, 22.0, 85.0, 22.0, 0.1, 60.0, 10.0, 1971.0, 0.0),
        ),
        coal_from_tuple(
            "弱煤",
            (0.8, 9.0, 35.0, 70.0, 12.0, 0.1, 90.0, 8.0, 1000.0, 0.0),
        ),
    ];
    let mut req = request(coals, None);
    req.specs = vec![Spec::lower("CSR", 67.0)];
    let optimum = solve(&req);
    assert!(optimum.ok, "{:?}", optimum.reason);
    assert!(value_of(&optimum, "CSR") >= 67.0 - 1e-6);
    req.fixed_ratios = Some(optimum.recipe.clone());
    assert!((value_of(&solve(&req), "CSR") - value_of(&optimum, "CSR")).abs() < 1e-5);
    req.fixed_ratios = Some(
        [("苏村".into(), 62.0), ("背沟".into(), 38.0)]
            .into_iter()
            .collect(),
    );
    let check = solve(&req);
    let expected = 68.14605030394887;
    assert!((value_of(&check, "CSR") - expected).abs() < 1e-8);
    assert_eq!(check.csr_stamp_estimate, Some(value_of(&check, "CSR")));
}
