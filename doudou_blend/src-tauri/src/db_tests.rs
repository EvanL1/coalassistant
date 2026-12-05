use super::*;
use tempfile::tempdir;

fn sample(name: &str) -> Value {
    json!({"name":name,"enabled":true,"archived":false,"S":1.8,"A":8.6,"V":21,"G":92,
        "Y":14.5,"CSR":54.5,"M":12,"petro":0.01,"fob":1500,"frt":null})
}

fn find(snapshot: &Value, name: &str) -> Value {
    snapshot["coals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|coal| coal["name"] == name)
        .unwrap()
        .clone()
}

#[test]
fn first_open_is_atomic_and_an_empty_pool_stays_empty() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("数据").join("coal.sqlite");
    let snapshots = std::thread::scope(|scope| {
        let first = scope.spawn(|| read(&path));
        let second = scope.spawn(|| read(&path));
        [
            first.join().unwrap().unwrap(),
            second.join().unwrap().unwrap(),
        ]
    });
    assert_eq!(snapshots[0]["coals"], snapshots[1]["coals"]);
    assert!(snapshots[0]["price_factor"]["benchmarks"].is_array());
    let conn = Connection::open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), (APPLICATION_ID, 1));
    conn.execute("DELETE FROM coals WHERE master_name IS NOT '灵煤'", [])
        .unwrap();
    let after = read(&path).unwrap();
    assert!(after["coals"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["name"] == "灵煤"));
}

#[test]
fn directly_edited_columns_survive_restart_and_stale_edits_are_rejected() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("work.sqlite");
    save_coal(&path, None, sample("现场测试北沟")).unwrap();
    let original = find(&read(&path).unwrap(), "现场测试北沟");
    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "UPDATE coals SET S=1.7,fob=1590 WHERE name='现场测试北沟'",
        [],
    )
    .unwrap();
    let mut stale = original.clone();
    stale["M"] = json!(11);
    assert!(save_coal(&path, Some(original.clone()), stale)
        .unwrap_err()
        .contains("刷新"));
    assert!(delete_coal(&path, original).unwrap_err().contains("刷新"));
    let latest = find(&read(&path).unwrap(), "现场测试北沟");
    assert_eq!(latest["S"], json!(1.7));
    assert_eq!(latest["fob"].as_f64(), Some(1590.0));
    // JS 会把数据库的 1590.0 提交成整数值，两种表示指向同一报价。
    let mut from_js = latest.clone();
    from_js["fob"] = json!(1590);
    let mut updated = from_js.clone();
    updated["M"] = json!(10);
    updated["frt"] = json!(55);
    save_coal(&path, Some(from_js), updated).unwrap();
    let updated = find(&read(&path).unwrap(), "现场测试北沟");
    assert_eq!(updated["S"], json!(1.7));
    assert_eq!(updated["M"].as_f64(), Some(10.0));
    delete_coal(&path, updated).unwrap();
    assert!(read(&path).unwrap()["coals"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["name"] != "现场测试北沟"));
}

#[test]
fn invalid_coal_and_name_collision_leave_previous_values_intact() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("work.sqlite");
    save_coal(&path, None, sample("测试甲")).unwrap();
    assert!(save_coal(&path, None, sample("测试甲")).is_err());
    let current = find(&read(&path).unwrap(), "测试甲");
    let mut invalid = current.clone();
    invalid["S"] = json!("1");
    assert!(save_coal(&path, Some(current.clone()), invalid).is_err());
    assert_eq!(find(&read(&path).unwrap(), "测试甲"), current);
    assert!(save_coal(&path, None, sample("灵煤")).is_err());
}

#[test]
fn contract_plan_and_measured_strength_survive_external_updates() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("work.sqlite");
    let mut contract = read(&path).unwrap()["contract"].clone();
    assert_eq!(contract["tons"].as_f64(), Some(10000.0));
    let original = contract.clone();
    contract["name"] = json!("冬季供应");
    contract["tons"] = json!(2800);
    contract["shovel_tons"] = json!(4.2);
    save_contract(&path, contract.clone(), original.clone()).unwrap();
    assert!(save_contract(&path, contract.clone(), original).is_err());
    let req = json!({"coals":[{"name":"样煤","props":{"S":1,"V":20,"G":80,"Y":15},"fob":1200,"frt":0}],
        "specs":[],"total_quantity":2800,"fixed_ratios":{"样煤":1}});
    let result: Value = serde_json::from_str(&blend_kit::solve_json(&req.to_string())).unwrap();
    let plan = json!({"contract":contract,"mode":"quote","kind":"eval","coals":[sample("样煤")],"result":result});
    save_plan(&path, plan.clone()).unwrap();
    let before = read(&path).unwrap();
    assert_eq!(before["contract"]["shovel_tons"].as_f64(), Some(4.2));
    let id = before["history"][0]["id"].as_i64().unwrap();
    set_measured(&path, id, 67.3, None).unwrap();
    assert!(set_measured(&path, id, f64::NAN, Some(67.3)).is_err());
    let conn = Connection::open(&path).unwrap();
    conn.execute("UPDATE contract SET tons=12000 WHERE id=1", [])
        .unwrap();
    assert!(set_measured(&path, id, 68.0, None).is_err());
    let after = read(&path).unwrap();
    assert_eq!(after["contract"]["tons"].as_f64(), Some(12000.0));
    assert_eq!(after["history"][0]["plan"], plan);
    assert_eq!(after["history"][0]["measured_csr"], json!(67.3));
}

#[test]
fn foreign_databases_are_not_claimed_or_modified() {
    let dir = tempdir().unwrap();
    for pragmas in ["", "PRAGMA application_id=120; PRAGMA user_version=1;"] {
        let path = dir.path().join(format!("foreign{}.sqlite", pragmas.len()));
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(&format!(
            "{pragmas} CREATE TABLE notes(n TEXT); INSERT INTO notes VALUES('原内容');"
        ))
        .unwrap();
        assert!(read(&path).is_err());
        assert_eq!(
            conn.query_row("SELECT n FROM notes", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "原内容"
        );
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='table'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }
}

#[test]
fn external_invalid_json_shapes_report_the_source() {
    let dir = tempdir().unwrap();
    let p = dir.path().join("external.sqlite3");
    read(&p).unwrap();
    let conn = Connection::open(&p).unwrap();
    for (query, label) in [
        ("UPDATE contract SET specs='[null]'", "合同"),
        (
            "UPDATE pricing SET price_factor='{\"benchmarks\":{}}'",
            "pricing",
        ),
        ("INSERT INTO history(plan) VALUES ('{}')", "history"),
    ] {
        conn.execute_batch("BEGIN").unwrap();
        conn.execute(query, []).unwrap();
        conn.execute_batch("COMMIT").unwrap();
        assert!(read(&p).unwrap_err().contains(label));
        match label {
            "合同" => {
                conn.execute("UPDATE contract SET specs='[]'", []).unwrap();
            }
            "pricing" => {
                conn.execute("UPDATE pricing SET price_factor='{\"adjusts\":[]}'", [])
                    .unwrap();
            }
            _ => {}
        }
    }
}

#[test]
fn older_files_gain_batch_tables_on_first_read() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("existing.sqlite3");
    let before = read(&path).unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("ALTER TABLE coals DROP COLUMN assay_analysis_id; DROP TABLE coal_assay_sources; DROP TABLE coal_assay_intervals; DROP TABLE coal_assay_samples;").unwrap();
    assert_eq!(read(&path).unwrap()["coals"], before["coals"]);
    conn.execute(
        "INSERT INTO coal_assay_samples
        (analysis_id,report_id,sample_date,sample_name,coal_use,classification_basis,rran)
        VALUES ('test-batch','R','2024-01-01','同名煤','用途待确认','报告',1.25)",
        [],
    )
    .unwrap();
    let samples = coal_assays(&path).unwrap();
    let sample = samples
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["analysis_id"] == "test-batch")
        .unwrap();
    assert!(conn
        .execute(
            "UPDATE coal_assay_samples SET petro_sd='未测' WHERE analysis_id='test-batch'",
            []
        )
        .is_err());
    assert_eq!(sample["rran"], 1.25);
    assert!(sample["rmax"].is_null());
    assert!(sample["petro_sd"].is_null());
}

#[test]
fn assay_selection_keeps_batches_separate_and_rejects_stale_changes() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("batches.sqlite");
    save_coal(&path, None, sample("测试来煤")).unwrap();
    let conn = Connection::open(&path).unwrap();
    for (id, sd) in [("test-1", Some(0.08)), ("test-2", None)] {
        conn.execute(
            "INSERT INTO coal_assay_samples
            (analysis_id,report_id,sample_date,sample_name,coal_use,classification_basis,rran,petro_sd)
            VALUES (?1,'R','2024-01-01','测试来煤','待确认','原始报告',0.921,?2)",
            params![id, sd],
        ).unwrap();
    }
    let snapshot = read(&path).unwrap();
    let original = find(&snapshot, "测试来煤");
    assert!(original["assay_analysis_id"].is_null());
    let mut linked = original.clone();
    linked["assay_analysis_id"] = json!("test-1");
    linked["assay"] = snapshot["assays"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["analysis_id"] == "test-1")
        .unwrap()
        .clone();
    save_coal(&path, Some(original.clone()), linked.clone()).unwrap();
    let saved = find(&read(&path).unwrap(), "测试来煤");
    assert_eq!(saved["assay_analysis_id"], "test-1");
    assert_eq!(saved["S"], original["S"]);
    assert!(save_coal(&path, Some(original), linked.clone())
        .unwrap_err()
        .contains("刷新"));

    conn.execute(
        "UPDATE coal_assay_samples SET rran=1.02 WHERE analysis_id='test-1'",
        [],
    )
    .unwrap();
    assert!(save_coal(&path, Some(saved.clone()), linked)
        .unwrap_err()
        .contains("化验批次"));
    let mut cleared = saved.clone();
    cleared["assay_analysis_id"] = Value::Null;
    save_coal(&path, Some(saved), cleared).unwrap();
    assert!(find(&read(&path).unwrap(), "测试来煤")["assay_analysis_id"].is_null());
}
