//! 数据库的备份和切换走 SQLite 快照；所有用户文件路径都由原生选择框取得。
use crate::{db, Database};
use rfd::FileDialog;
use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tauri::State;
use tempfile::NamedTempFile;

pub fn initial_path(directory: &Path, preferences: &Path) -> io::Result<PathBuf> {
    match fs::read(preferences) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(directory.join("配煤.sqlite3")),
        Err(error) => Err(error),
    }
}

fn verify_database(path: &Path) -> Result<(), String> {
    let source = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let application: i64 = source
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if application != db::APPLICATION_ID {
        return Err("这个文件不是豆哥配煤桌面版数据库。".into());
    }
    Ok(())
}

fn backup(source: &Path, target: &Path) -> Result<(), String> {
    verify_database(source)?;
    if target.exists() {
        return Err("请为这次备份选择一个新文件名。".into());
    }
    let directory = target.parent().ok_or("备份目录无效")?;
    let temporary = NamedTempFile::new_in(directory)
        .map_err(|e| e.to_string())?
        .into_temp_path();
    let connection = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    connection
        .backup("main", &temporary, None)
        .map_err(|e| e.to_string())?;
    verify_database(&temporary)?;
    temporary
        .persist_noclobber(target)
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn backup_database(state: State<'_, Database>) -> Result<bool, String> {
    let Some(target) = FileDialog::new()
        .set_title("备份数据库")
        .add_filter("配煤数据库", &["sqlite3"])
        .set_file_name("配煤备份.sqlite3")
        .save_file()
    else {
        return Ok(false);
    };
    backup(&state.path()?, &target)?;
    Ok(true)
}

#[tauri::command]
pub async fn open_database(
    state: State<'_, Database>,
) -> Result<Option<serde_json::Value>, String> {
    let Some(path) = FileDialog::new()
        .set_title("打开配煤数据库")
        .add_filter("SQLite 数据库", &["sqlite3", "db", "sqlite"])
        .pick_file()
    else {
        return Ok(None);
    };
    verify_database(&path)?;
    let snapshot = db::read(&path)?;
    let directory = state.preferences.parent().ok_or("配置目录无效")?;
    let mut choice = NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut choice, &path).map_err(|e| e.to_string())?;
    choice.as_file().sync_all().map_err(|e| e.to_string())?;
    let mut active = state.path.lock().map_err(|_| "数据库正在切换")?;
    choice
        .persist(&state.preferences)
        .map_err(|e| e.to_string())?;
    *active = path;
    Ok(Some(snapshot))
}

#[tauri::command]
pub async fn export_order(content: String) -> Result<bool, String> {
    let Some(target) = FileDialog::new()
        .set_title("导出采购清单")
        .add_filter("文本清单", &["txt"])
        .set_file_name("配煤采购清单.txt")
        .save_file()
    else {
        return Ok(false);
    };
    if !target
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
    {
        return Err("采购清单请保存为 .txt 文件。".into());
    }
    let mut file =
        NamedTempFile::new_in(target.parent().ok_or("目录无效")?).map_err(|e| e.to_string())?;
    file.write_all(&[0xef, 0xbb, 0xbf])
        .and_then(|()| file.write_all(content.as_bytes()))
        .and_then(|()| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    file.persist(target).map_err(|e| e.to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_is_editable_independent_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("原始.sqlite3");
        let dest = dir.path().join("备份.sqlite3");
        db::read(&source).unwrap();
        backup(&source, &dest).unwrap();
        let saved = Connection::open(&dest).unwrap();
        saved
            .execute("UPDATE contract SET name='恢复后的合同'", [])
            .unwrap();
        assert_eq!(db::read(&dest).unwrap()["contract"]["name"], "恢复后的合同");
        assert_ne!(
            db::read(&source).unwrap()["contract"]["name"],
            "恢复后的合同"
        );
        assert!(backup(&source, &dest).is_err());
        let other = dir.path().join("其他.db");
        Connection::open(&other)
            .unwrap()
            .execute("CREATE TABLE other(id)", [])
            .unwrap();
        assert!(verify_database(&other).is_err());
    }
}
