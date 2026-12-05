#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod db;
mod files;

use serde_json::Value;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{Manager, State};

struct Database {
    path: Mutex<PathBuf>,
    preferences: PathBuf,
}

impl Database {
    fn path(&self) -> Result<PathBuf, String> {
        let path = self
            .path
            .lock()
            .map_err(|_| "数据库正在切换，请重新打开应用")?
            .clone();
        if self.preferences.exists() && !path.is_file() {
            return Err("上次选用的数据库文件已移动，请重新打开数据库。".into());
        }
        Ok(path)
    }
}

#[tauri::command]
fn read(state: State<'_, Database>) -> Result<Value, String> {
    db::read(&state.path()?)
}

#[tauri::command]
fn coal_assays(state: State<'_, Database>) -> Result<Value, String> {
    db::coal_assays(&state.path()?)
}

#[tauri::command]
fn save_coal(
    state: State<'_, Database>,
    previous: Option<Value>,
    coal: Value,
) -> Result<(), String> {
    db::save_coal(&state.path()?, previous, coal)
}

#[tauri::command]
fn delete_coal(state: State<'_, Database>, previous: Value) -> Result<(), String> {
    db::delete_coal(&state.path()?, previous)
}

#[tauri::command]
fn save_contract(
    state: State<'_, Database>,
    contract: Value,
    previous: Value,
) -> Result<(), String> {
    db::save_contract(&state.path()?, contract, previous)
}

#[tauri::command]
fn save_plan(state: State<'_, Database>, plan: Value) -> Result<(), String> {
    db::save_plan(&state.path()?, plan)
}

#[tauri::command]
fn set_measured(
    state: State<'_, Database>,
    id: i64,
    csr: f64,
    previous: Option<f64>,
) -> Result<(), String> {
    db::set_measured(&state.path()?, id, csr, previous)
}

#[tauri::command]
async fn solve(input: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || blend_kit::solve_json(&input))
        .await
        .map_err(|_| "配煤计算意外结束".into())
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let directory = app.path().app_local_data_dir()?;
            std::fs::create_dir_all(&directory)?;
            let preferences = directory.join("database-path.json");
            let path = files::initial_path(&directory, &preferences)?;
            app.manage(Database {
                path: Mutex::new(path),
                preferences,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            read,
            coal_assays,
            save_coal,
            delete_coal,
            save_contract,
            save_plan,
            set_measured,
            solve,
            files::backup_database,
            files::open_database,
            files::export_order
        ])
        .run(tauri::generate_context!())
        .expect("豆哥配煤桌面程序启动失败");
}
