// Portal Protocol — Squad Planner storage.
//
// Plans live in SQLite, not config.json. Folders are rows with parent_id;
// rosters own subgroups, slots and slot roles. One plan edit is one transaction.

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use tauri::{command, AppHandle, Manager};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlanSlot {
    pub id: String,
    pub profession_id: Option<i64>,
    pub elite_spec_id: Option<i64>,
    pub roles: Vec<String>,
    pub player_name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlanSubgroup {
    pub id: String,
    pub slots: Vec<PlanSlot>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SquadPlan {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub encounter_tag: Option<String>,
    pub banner: Option<String>,
    pub subtitle: Option<String>,
    pub accent: Option<String>,
    pub notes: Option<String>,
    pub subgroups: Vec<PlanSubgroup>,
    pub children: Vec<SquadPlan>,
    pub created_at: i64,
    pub updated_at: i64,
}

struct PlanRow {
    plan: SquadPlan,
    parent_id: Option<String>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn new_id(prefix: &str) -> String {
    format!("{}_{}", prefix, now_ms())
}

fn migration_flag(app: &AppHandle) -> std::path::PathBuf {
    app.path()
        .app_config_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
        .join("squad_plans_migrated.flag")
}

fn load_tree(conn: &Connection, id: &str) -> Result<SquadPlan, String> {
    let plan = conn
        .query_row(
            "SELECT id, name, kind, encounter_tag, banner, subtitle, accent, notes, created_at, updated_at
             FROM squad_plans WHERE id = ?1",
            params![id],
            |row| {
                Ok(SquadPlan {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    kind: row.get(2)?,
                    encounter_tag: row.get(3)?,
                    banner: row.get(4)?,
                    subtitle: row.get(5)?,
                    accent: row.get(6)?,
                    notes: row.get(7)?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                    ..Default::default()
                })
            },
        )
        .map_err(|e| e.to_string())?;

    let mut plan = plan;
    let mut sg_stmt = conn
        .prepare("SELECT id FROM squad_subgroups WHERE plan_id = ?1 ORDER BY position")
        .map_err(|e| e.to_string())?;
    let sg_ids: Vec<String> = sg_stmt
        .query_map(params![id], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();
    drop(sg_stmt);

    for sg_id in sg_ids {
        let mut subgroup = PlanSubgroup { id: sg_id.clone(), slots: Vec::new() };
        let mut slot_stmt = conn
            .prepare("SELECT id, profession_id, elite_spec_id, player_name FROM squad_slots WHERE subgroup_id = ?1 ORDER BY position")
            .map_err(|e| e.to_string())?;
        let slot_rows: Vec<(String, Option<i64>, Option<i64>, Option<String>)> = slot_stmt
            .query_map(params![&sg_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();
        drop(slot_stmt);

        for (slot_id, profession_id, elite_spec_id, player_name) in slot_rows {
            let mut role_stmt = conn
                .prepare("SELECT role FROM slot_roles WHERE slot_id = ?1 ORDER BY position")
                .map_err(|e| e.to_string())?;
            let roles: Vec<String> = role_stmt
                .query_map(params![&slot_id], |row| row.get(0))
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            subgroup.slots.push(PlanSlot {
                id: slot_id,
                profession_id,
                elite_spec_id,
                roles,
                player_name,
            });
        }
        plan.subgroups.push(subgroup);
    }

    let mut child_stmt = conn
        .prepare("SELECT id FROM squad_plans WHERE parent_id = ?1 ORDER BY position")
        .map_err(|e| e.to_string())?;
    let child_ids: Vec<String> = child_stmt
        .query_map(params![id], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();
    drop(child_stmt);
    for child_id in child_ids {
        plan.children.push(load_tree(conn, &child_id)?);
    }
    Ok(plan)
}

fn build_forest(rows: &[PlanRow], parent: Option<&str>) -> Vec<SquadPlan> {
    rows.iter()
        .filter(|r| r.parent_id.as_deref() == parent)
        .map(|r| {
            let mut plan = r.plan.clone();
            plan.children = build_forest(rows, Some(&plan.id));
            plan
        })
        .collect()
}

fn insert_tree(
    conn: &Connection,
    plan: &SquadPlan,
    parent_id: Option<&str>,
    position: i64,
    depth: i32,
) -> Result<(), String> {
    if depth > 1 {
        return Err("Planner folders cannot be nested.".to_string());
    }
    if plan.kind == "folder" && parent_id.is_some() {
        return Err("Planner folders cannot live inside another folder.".to_string());
    }
    if plan.kind != "folder" && !plan.children.is_empty() {
        return Err("Planner rosters cannot contain children.".to_string());
    }
    conn.execute(
        "INSERT INTO squad_plans (id, name, kind, parent_id, position, encounter_tag, banner,
                                  subtitle, accent, notes, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            plan.id,
            plan.name,
            plan.kind,
            parent_id,
            position,
            plan.encounter_tag,
            plan.banner,
            plan.subtitle,
            plan.accent,
            plan.notes,
            plan.created_at,
            plan.updated_at,
        ],
    )
    .map_err(|e| e.to_string())?;

    for (gi, group) in plan.subgroups.iter().enumerate() {
        conn.execute(
            "INSERT INTO squad_subgroups (id, plan_id, position) VALUES (?1, ?2, ?3)",
            params![group.id, plan.id, gi as i64],
        )
        .map_err(|e| e.to_string())?;
        for (si, slot) in group.slots.iter().enumerate() {
            conn.execute(
                "INSERT INTO squad_slots (id, subgroup_id, position, profession_id, elite_spec_id, player_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    slot.id,
                    group.id,
                    si as i64,
                    slot.profession_id,
                    slot.elite_spec_id,
                    slot.player_name,
                ],
            )
            .map_err(|e| e.to_string())?;
            for (ri, role) in slot.roles.iter().enumerate() {
                conn.execute(
                    "INSERT INTO slot_roles (slot_id, role, position) VALUES (?1, ?2, ?3)",
                    params![slot.id, role, ri as i64],
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }

    for (ci, child) in plan.children.iter().enumerate() {
        insert_tree(conn, child, Some(&plan.id), ci as i64, depth + 1)?;
    }
    Ok(())
}

fn reassign_ids(plan: &mut SquadPlan) {
    plan.id = new_id("plan");
    for group in plan.subgroups.iter_mut() {
        group.id = new_id("sg");
        for slot in group.slots.iter_mut() {
            slot.id = new_id("slot");
        }
    }
    for child in plan.children.iter_mut() {
        reassign_ids(child);
    }
}

#[command]
pub fn list_squad_plans(app: AppHandle) -> Result<Vec<SquadPlan>, String> {
    let conn = crate::db::open_db(&app)?;
    let mut rows: Vec<PlanRow> = Vec::new();

    let mut stmt = conn
        .prepare("SELECT id, name, kind, encounter_tag, banner, subtitle, accent, notes, created_at, updated_at, parent_id
                  FROM squad_plans ORDER BY position")
        .map_err(|e| e.to_string())?;
    let plan_rows = stmt
        .query_map([], |row| {
            Ok((
                SquadPlan {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    kind: row.get(2)?,
                    encounter_tag: row.get(3)?,
                    banner: row.get(4)?,
                    subtitle: row.get(5)?,
                    accent: row.get(6)?,
                    notes: row.get(7)?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                    ..Default::default()
                },
                row.get::<_, Option<String>>(10)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect::<Vec<_>>();
    drop(stmt);

    for (plan, parent_id) in plan_rows {
        rows.push(PlanRow { plan, parent_id });
    }

    // Attach subgroups, slots and roles to every plan row.
    let ids: Vec<String> = rows.iter().map(|r| r.plan.id.clone()).collect();
    for id in ids {
        let mut sg_stmt = conn
            .prepare("SELECT id FROM squad_subgroups WHERE plan_id = ?1 ORDER BY position")
            .map_err(|e| e.to_string())?;
        let sg_ids: Vec<String> = sg_stmt
            .query_map(params![id], |row| row.get(0))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();
        drop(sg_stmt);

        let mut subgroups = Vec::new();
        for sg_id in sg_ids {
            let mut subgroup = PlanSubgroup { id: sg_id.clone(), slots: Vec::new() };
            let mut slot_stmt = conn
                .prepare("SELECT id, profession_id, elite_spec_id, player_name FROM squad_slots WHERE subgroup_id = ?1 ORDER BY position")
                .map_err(|e| e.to_string())?;
            let slot_rows: Vec<(String, Option<i64>, Option<i64>, Option<String>)> = slot_stmt
                .query_map(params![&sg_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            drop(slot_stmt);
            for (slot_id, profession_id, elite_spec_id, player_name) in slot_rows {
                let mut role_stmt = conn
                    .prepare("SELECT role FROM slot_roles WHERE slot_id = ?1 ORDER BY position")
                    .map_err(|e| e.to_string())?;
                let roles: Vec<String> = role_stmt
                    .query_map(params![&slot_id], |row| row.get(0))
                    .map_err(|e| e.to_string())?
                    .filter_map(|r| r.ok())
                    .collect();
                subgroup.slots.push(PlanSlot {
                    id: slot_id,
                    profession_id,
                    elite_spec_id,
                    roles,
                    player_name,
                });
            }
            subgroups.push(subgroup);
        }
        if let Some(row) = rows.iter_mut().find(|r| r.plan.id == id) {
            row.plan.subgroups = subgroups;
        }
    }

    Ok(build_forest(&rows, None))
}

#[command]
pub fn save_squad_plan(app: AppHandle, plan: SquadPlan, parent_id: Option<String>) -> Result<(), String> {
    let mut conn = crate::db::open_db(&app)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM squad_plans WHERE id = ?1", params![plan.id])
        .map_err(|e| e.to_string())?;
    insert_tree(&tx, &plan, parent_id.as_deref(), 0, 0)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

#[command]
pub fn delete_squad_plan(app: AppHandle, id: String) -> Result<(), String> {
    let conn = crate::db::open_db(&app)?;
    conn.execute("DELETE FROM squad_plans WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[command]
pub fn duplicate_squad_plan(app: AppHandle, id: String) -> Result<String, String> {
    let conn = crate::db::open_db(&app)?;
    let mut plan = load_tree(&conn, &id)?;
    reassign_ids(&mut plan);
    plan.name = format!("{} (copy)", plan.name);
    let new_id = plan.id.clone();
    drop(conn);

    let mut conn = crate::db::open_db(&app)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    insert_tree(&tx, &plan, None, 0, 0)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(new_id)
}

#[command]
pub fn migrate_squad_plans_from_config(app: AppHandle) -> Result<usize, String> {
    let flag = migration_flag(&app);
    if flag.exists() {
        return Ok(0);
    }
    let path = crate::config::get_config_path(&app);
    if !path.exists() {
        let _ = std::fs::write(&flag, b"migrated\n");
        return Ok(0);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let legacy = value.get("squad_plans").cloned().unwrap_or(serde_json::json!([]));
    let plans: Vec<SquadPlan> = serde_json::from_value(legacy).unwrap_or_default();

    let conn = crate::db::open_db(&app)?;
    let existing: i64 = conn
        .query_row("SELECT COUNT(*) FROM squad_plans", [], |row| row.get(0))
        .unwrap_or(0);
    drop(conn);

    if existing == 0 && !plans.is_empty() {
        let mut conn = crate::db::open_db(&app)?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for (i, plan) in plans.iter().enumerate() {
            insert_tree(&tx, plan, None, i as i64, 0)?;
        }
        tx.commit().map_err(|e| e.to_string())?;
    }
    let _ = std::fs::write(&flag, b"migrated\n");
    Ok(plans.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        conn
    }

    fn sample_tree() -> SquadPlan {
        let slot = PlanSlot {
            id: "slot-1".to_string(),
            profession_id: Some(7),
            elite_spec_id: Some(40),
            roles: vec!["quick_heal".to_string(), "portal".to_string()],
            player_name: Some("Mestiak".to_string()),
        };
        let roster = SquadPlan {
            id: "roster-1".to_string(),
            name: "W4 SC".to_string(),
            kind: "roster".to_string(),
            notes: Some("Stack at eye".to_string()),
            subgroups: vec![PlanSubgroup {
                id: "sg-1".to_string(),
                slots: vec![slot],
            }],
            ..Default::default()
        };
        SquadPlan {
            id: "folder-1".to_string(),
            name: "Raids".to_string(),
            kind: "folder".to_string(),
            children: vec![roster],
            ..Default::default()
        }
    }

    #[test]
    fn insert_and_load_tree_preserves_roles_and_notes() {
        let conn = test_conn();
        insert_tree(&conn, &sample_tree(), None, 0, 0).unwrap();
        let loaded = load_tree(&conn, "folder-1").unwrap();
        assert_eq!(loaded.name, "Raids");
        assert_eq!(loaded.children.len(), 1);
        let roster = &loaded.children[0];
        assert_eq!(roster.notes.as_deref(), Some("Stack at eye"));
        let slot = &roster.subgroups[0].slots[0];
        assert_eq!(slot.profession_id, Some(7));
        assert_eq!(slot.player_name.as_deref(), Some("Mestiak"));
        assert_eq!(slot.roles, vec!["quick_heal", "portal"]);
    }

    #[test]
    fn delete_folder_cascades_to_children() {
        let conn = test_conn();
        insert_tree(&conn, &sample_tree(), None, 0, 0).unwrap();
        conn.execute("DELETE FROM squad_plans WHERE id = ?1", params!["folder-1"])
            .unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM squad_plans", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
        let slots: i64 = conn
            .query_row("SELECT COUNT(*) FROM squad_slots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(slots, 0);
    }

    #[test]
    fn duplicate_ids_are_regenerated() {
        let mut plan = sample_tree();
        let old_root = plan.id.clone();
        let old_slot = plan.children[0].subgroups[0].slots[0].id.clone();
        reassign_ids(&mut plan);
        assert_ne!(plan.id, old_root);
        assert_ne!(plan.children[0].subgroups[0].slots[0].id, old_slot);
    }

    #[test]
    fn nested_folders_are_rejected() {
        let conn = test_conn();
        let mut folder = sample_tree();
        folder.children[0].kind = "folder".to_string();
        let result = insert_tree(&conn, &folder, None, 0, 0);
        assert!(result.is_err());
    }
}
