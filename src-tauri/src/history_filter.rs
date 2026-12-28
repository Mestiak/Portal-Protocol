use crate::uploader::UploadRecord;
use rusqlite::{Connection, Row};
use rusqlite::types::Value;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

/// All columns returned by the filtered-history query and by the full-history
/// loader. Kept as one list so the row mapper and the query cannot drift apart.
pub const HISTORY_COLUMNS: &str = "file_path, file_name, timestamp, status, stage, url, boss_name, success, duration, is_cm, cm_verified, is_lcm, is_quick_play, num_players, players, error_msg, boss_hp_left, ca_arms, twin_largos, eyes, voice_claw, aetherblade, old_lions_court, diagnostics, is_convergence, kaineng_phases, ura_health_regen, is_wvw, wvw_enemy_count, recorded_account, recorded_at, boss_duration, group_dps, is_story, map_id, notes, wingman_status, wingman_account, discord_pending, ei_done, upload_done, vl_rank, boss_icon, instance_name, bosses_hp, bosses_phases, local_fallback, dragonvoid_add_evidence, cerus_empowered_stacks, is_favorite, cm_source, lcm_source, qp_source";

/// Map one history row to the record shape used by the frontend.
pub fn row_to_upload_record(row: &Row<'_>) -> rusqlite::Result<UploadRecord> {
    Ok(UploadRecord {
        file_path: row.get(0)?,
        file_name: row.get(1)?,
        timestamp: row.get(2).unwrap_or_default(),
        status: row.get(3).unwrap_or_default(),
        stage: row.get(4).ok(),
        url: row.get(5).ok(),
        boss_name: row.get(6).ok(),
        success: row.get::<_, Option<i64>>(7).ok().flatten().map(|v| v != 0),
        duration: row.get(8).ok(),
        is_cm: row.get::<_, Option<i64>>(9).ok().flatten().map(|v| v != 0),
        cm_verified: row.get::<_, Option<i64>>(10).ok().flatten().map(|v| v != 0),
        is_lcm: row.get::<_, Option<i64>>(11).ok().flatten().map(|v| v != 0),
        is_quick_play: row.get::<_, Option<i64>>(12).ok().flatten().map(|v| v != 0),
        num_players: row.get::<_, Option<i64>>(13).ok().flatten().map(|v| v as u32),
        players: row.get::<_, Option<String>>(14).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        error_msg: row.get(15).ok(),
        boss_hp_left: row.get(16).ok(),
        ca_arms: row.get::<_, Option<String>>(17).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        twin_largos: row.get::<_, Option<String>>(18).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        eyes: row.get::<_, Option<String>>(19).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        voice_claw: row.get::<_, Option<String>>(20).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        aetherblade: row.get::<_, Option<String>>(21).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        old_lions_court: row.get::<_, Option<String>>(22).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        diagnostics: row.get::<_, Option<String>>(23).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        is_convergence: row.get::<_, Option<i64>>(24).ok().flatten().map(|v| v != 0),
        kaineng_phases: row.get::<_, Option<String>>(25).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        ura_health_regen: row.get(26).ok(),
        is_wvw: row.get::<_, Option<i64>>(27).ok().flatten().map(|v| v != 0),
        wvw_enemy_count: row.get::<_, Option<i64>>(28).ok().flatten().map(|v| v as usize),
        recorded_account: row.get(29).ok(),
        recorded_at: row.get(30).ok(),
        boss_duration: row.get(31).ok(),
        group_dps: row.get(32).ok(),
        is_story: row.get::<_, Option<i64>>(33).ok().flatten().map(|v| v != 0),
        map_id: row.get::<_, Option<i64>>(34).ok().flatten().map(|v| v as u16),
        notes: row.get::<_, Option<String>>(35).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
        wingman_status: row.get(36).ok(),
        wingman_account: row.get(37).ok(),
        discord_pending: row.get::<_, Option<i64>>(38).ok().flatten().map(|v| v != 0),
        ei_done: row.get::<_, Option<i64>>(39).ok().flatten().map(|v| v != 0),
        upload_done: row.get::<_, Option<i64>>(40).ok().flatten().map(|v| v != 0),
        vl_rank: row.get::<_, Option<String>>(41).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        boss_icon: row.get(42).ok(),
        instance_name: row.get(43).ok(),
        bosses_hp: row.get::<_, Option<String>>(44).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        bosses_phases: row.get::<_, Option<String>>(45).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        local_fallback: row.get::<_, Option<i64>>(46).ok().flatten().map(|v| v != 0).unwrap_or(false),
        dragonvoid_add_evidence: row.get::<_, Option<String>>(47).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
        cerus_empowered_stacks: row.get::<_, Option<i64>>(48).ok().flatten().map(|v| v as u32),
        ei_log_id: None,
        ei_version: None,
        is_favorite: row.get::<_, Option<i64>>(49).ok().flatten().map(|v| v != 0),
        cm_source: row.get::<_, Option<String>>(50).ok().flatten(),
        lcm_source: row.get::<_, Option<String>>(51).ok().flatten(),
        qp_source: row.get::<_, Option<String>>(52).ok().flatten(),
    })
}

/// Cleaned boss key used by the History boss filter and stored in the DB.
pub fn boss_key_for(boss: Option<&str>) -> String {
    boss.map(clean).unwrap_or_default()
}

/// Encounter type used by the History type filter and stored in the DB.
pub fn encounter_type_for(log: &UploadRecord) -> &'static str {
    encounter_type(log)
}

/// One-time backfill for databases created before boss_key/encounter_type
/// existed. Recomputes both derived columns from the raw row data.
pub fn backfill_history_keys(conn: &Connection) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare(
        "SELECT file_path, boss_name, is_convergence, num_players FROM history
         WHERE boss_key IS NULL OR boss_key = '' OR encounter_type IS NULL OR encounter_type = ''",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<i64>>(3)?,
        ))
    })?;
    let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    let mut update = conn.prepare(
        "UPDATE history SET boss_key = ?1, encounter_type = ?2 WHERE file_path = ?3",
    )?;
    let mut changed = 0usize;
    for (path, boss, convergence, num_players) in rows {
        let key = boss_key_for(boss.as_deref());
        let kind = encounter_type_for(&UploadRecord {
            file_path: path.clone(),
            boss_name: boss.clone(),
            is_convergence: convergence.map(|v| v != 0),
            num_players: num_players.map(|v| v as u32),
            ..Default::default()
        });
        update.execute(rusqlite::params![key, kind, path])?;
        changed += 1;
    }
    Ok(changed)
}

/// Re-evaluate the derived boss key and encounter type for rows whose stored
/// values no longer match the current classification rules. It scans every row
/// so genuine Ura rows stored as another type are fixed too, not just rows keyed
/// as Ura that are actually another boss. Rows that already match are left
/// untouched, so the migration is idempotent.
pub fn reclassify_history_derived(conn: &Connection) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare(
        "SELECT file_path, boss_name, is_convergence, num_players, boss_key, encounter_type
         FROM history",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<i64>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);

    let mut update = conn.prepare(
        "UPDATE history SET boss_key = ?1, encounter_type = ?2 WHERE file_path = ?3",
    )?;
    let mut changed = 0usize;
    for (path, boss, convergence, num_players, key, kind) in rows {
        let record = UploadRecord {
            file_path: path.clone(),
            boss_name: boss.clone(),
            is_convergence: convergence.map(|v| v != 0),
            num_players: num_players.map(|v| v as u32),
            ..Default::default()
        };
        let expected_key = boss_key_for(boss.as_deref());
        let expected_kind = encounter_type_for(&record);
        let needs_fix = match (&key, &kind) {
            (Some(stored_key), Some(stored_kind)) => {
                stored_key != &expected_key || stored_kind != &expected_kind
            }
            _ => true,
        };
        if !needs_fix {
            continue;
        }
        update.execute(rusqlite::params![expected_key, expected_kind, path])?;
        changed += 1;
    }
    Ok(changed)
}

/// Filters applied server-side to the history table.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct HistoryFilters {
    pub result: Option<String>,      // "all" | "success" | "failure"
    pub cm_mode: Option<String>,     // "all" | "cm" | "lcm" | "normal" | "quickplay"
    pub boss: Option<String>,       // "all" or cleaned boss key
    pub profession: Option<i64>,     // base profession id or elite spec id
    pub profession_kind: Option<String>, // "core" | "spec"
    pub has_notes: Option<bool>,
    pub is_favorite: Option<bool>,
    pub vl_rank: Option<String>,     // "all" | "none" | "any" | rank id
    pub date_from: Option<String>,   // "YYYY-MM-DD"
    pub date_to: Option<String>,
    pub time_from: Option<String>,   // "HH:MM"
    pub time_to: Option<String>,
    pub search: Option<String>,
    pub encounter_type: Option<String>, // "all" | ... (client-classified; handled client-side)
}

#[derive(Debug, Serialize)]
pub struct FilteredPage {
    pub rows: Vec<UploadRecord>,
    pub total: usize,
}
pub fn query_filtered(app: &AppHandle, f: &HistoryFilters, page: usize, limit: usize) -> Result<FilteredPage, String> {
    let conn = crate::db::open_db(app).map_err(|e| e.to_string())?;
    query_filtered_conn(&conn, f, page, limit)
}

fn push_condition(conditions: &mut Vec<String>, values: &mut Vec<Value>, sql: &str, params: Vec<Value>) {
    conditions.push(sql.to_string());
    values.extend(params);
}

fn query_filtered_conn(conn: &Connection, f: &HistoryFilters, page: usize, limit: usize) -> Result<FilteredPage, String> {
    let limit = limit.clamp(1, 200);
    let mut conditions: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();

    // result
    if let Some(r) = f.result.as_deref().filter(|r| *r != "all") {
        match r {
            "success" => push_condition(&mut conditions, &mut values, "success = 1", vec![]),
            "failure" => push_condition(&mut conditions, &mut values, "success = 0", vec![]),
            _ => {}
        }
    }

    // boss (cleaned key stored at write time)
    if let Some(boss) = f.boss.as_deref().filter(|b| *b != "all") {
        push_condition(
            &mut conditions,
            &mut values,
            "boss_key = ?",
            vec![Value::Text(boss.to_string())],
        );
    }

    // mode
    match f.cm_mode.as_deref().filter(|m| *m != "all") {
        Some("cm") => push_condition(
            &mut conditions,
            &mut values,
            "(is_cm = 1 AND (is_lcm IS NULL OR is_lcm = 0))",
            vec![],
        ),
        Some("lcm") => push_condition(&mut conditions, &mut values, "is_lcm = 1", vec![]),
        Some("normal") => push_condition(
            &mut conditions,
            &mut values,
            "(is_cm IS NULL OR is_cm = 0) AND (is_lcm IS NULL OR is_lcm = 0) AND (is_quick_play IS NULL OR is_quick_play = 0)",
            vec![],
        ),
        Some("quickplay") => push_condition(&mut conditions, &mut values, "is_quick_play = 1", vec![]),
        _ => {}
    }

    // encounter type (persisted at write time)
    if let Some(t) = f.encounter_type.as_deref().filter(|t| *t != "all") {
        push_condition(
            &mut conditions,
            &mut values,
            "encounter_type = ?",
            vec![Value::Text(t.to_string())],
        );
    }

    // VL rank (JSON array on vl_rank)
    match f.vl_rank.as_deref().filter(|v| *v != "all") {
        Some("none") => push_condition(
            &mut conditions,
            &mut values,
            "(vl_rank IS NULL OR vl_rank = '[]')",
            vec![],
        ),
        Some("any") => push_condition(
            &mut conditions,
            &mut values,
            "(vl_rank IS NOT NULL AND vl_rank <> '[]')",
            vec![],
        ),
        Some(rank) => push_condition(
            &mut conditions,
            &mut values,
            "EXISTS (SELECT 1 FROM json_each(vl_rank) AS ranks WHERE ranks.value = ?)",
            vec![Value::Text(rank.to_string())],
        ),
        None => {}
    }

    // profession / elite spec (JSON array on players)
    if let Some(want) = f.profession {
        let kind = f.profession_kind.as_deref().unwrap_or("core");
        let field = if kind == "spec" {
            "json_extract(p.value, '$.elite_spec')"
        } else {
            "json_extract(p.value, '$.profession')"
        };
        push_condition(
            &mut conditions,
            &mut values,
            &format!("EXISTS (SELECT 1 FROM json_each(players) AS p WHERE {field} = ?)"),
            vec![Value::Integer(want)],
        );
    }

    // notes / favorite
    if f.has_notes == Some(true) {
        push_condition(
            &mut conditions,
            &mut values,
            "COALESCE(json_array_length(notes), 0) > 0",
            vec![],
        );
    }
    if f.is_favorite == Some(true) {
        push_condition(&mut conditions, &mut values, "is_favorite = 1", vec![]);
    }

    // date/time ranges
    if let Some(from) = f.date_from.as_deref().filter(|s| !s.is_empty()) {
        push_condition(
            &mut conditions,
            &mut values,
            "substr(timestamp, 1, 10) >= ?",
            vec![Value::Text(from.to_string())],
        );
    }
    if let Some(to) = f.date_to.as_deref().filter(|s| !s.is_empty()) {
        push_condition(
            &mut conditions,
            &mut values,
            "substr(timestamp, 1, 10) <= ?",
            vec![Value::Text(to.to_string())],
        );
    }
    if let Some(from) = f.time_from.as_deref().filter(|s| !s.is_empty()) {
        push_condition(
            &mut conditions,
            &mut values,
            "substr(timestamp, 12, 5) >= ?",
            vec![Value::Text(from.to_string())],
        );
    }
    if let Some(to) = f.time_to.as_deref().filter(|s| !s.is_empty()) {
        push_condition(
            &mut conditions,
            &mut values,
            "substr(timestamp, 12, 5) <= ?",
            vec![Value::Text(to.to_string())],
        );
    }

    // free-text search across boss and player display/account names
    if let Some(q) = f.search.as_deref() {
        let q = q.trim();
        if !q.is_empty() {
            let escaped = q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            let like = format!("%{escaped}%");
            push_condition(
                &mut conditions,
                &mut values,
                "(boss_name LIKE ? ESCAPE '\\' OR EXISTS (SELECT 1 FROM json_each(players) AS p WHERE json_extract(p.value, '$.display_name') LIKE ? ESCAPE '\\' OR json_extract(p.value, '$.account') LIKE ? ESCAPE '\\'))",
                vec![
                    Value::Text(like.clone()),
                    Value::Text(like.clone()),
                    Value::Text(like),
                ],
            );
        }
    }

    let where_sql = if conditions.is_empty() {
        "1=1".to_string()
    } else {
        // Preserve the existing behavior: an in-flight or unparsed log is in
        // every filtered result, because it has no reliable classification yet.
        format!("(boss_name IS NULL OR status = 'Uploading' OR {})", conditions.join(" AND "))
    };

    let count_sql = format!("SELECT COUNT(*) FROM history WHERE {where_sql}");
    let mut count_stmt = conn.prepare(&count_sql).map_err(|e| e.to_string())?;
    let total: usize = count_stmt
            .query_row(rusqlite::params_from_iter(values.iter().cloned()), |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())? as usize;

    let offset = page.saturating_mul(limit);
    let data_sql = format!(
        "SELECT {HISTORY_COLUMNS} FROM history WHERE {where_sql} ORDER BY timestamp DESC, file_path DESC LIMIT ? OFFSET ?"
    );
    let mut data_values = values.clone();
    data_values.push(Value::Integer(limit as i64));
    data_values.push(Value::Integer(offset as i64));
    let mut data_stmt = conn.prepare(&data_sql).map_err(|e| e.to_string())?;
    let mapped = data_stmt
        .query_map(rusqlite::params_from_iter(data_values.into_iter()), row_to_upload_record)
        .map_err(|e| e.to_string())?;
    let rows = mapped
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;

    Ok(FilteredPage { rows, total })
}

fn clean(s: &str) -> String {
    let name: String = s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    if name.contains("umbriel") {
        return "umbriel".to_string();
    }
    if name.contains("greer") {
        return "greer".to_string();
    }
    if name.contains("decima") {
        return "decima".to_string();
    }
    if name == "ura"
        || name == "urathesteamshrieker"
        || name.starts_with("urathesteamshrieker")
    {
        return "ura".to_string();
    }
    if name == "oldlion" || name == "oldlionscourt" {
        return "oldlionscourt".to_string();
    }
    if name == "samaroq" || name == "samarog" {
        return "samarog".to_string();
    }
    if name == "captainmaitrin" || name == "maitrin" {
        return "captainmaitrin".to_string();
    }
    if name == "aetherbladehideout" {
        return "aetherbladehideout".to_string();
    }
    if name == "ministerli" || name == "kainengoverlook" {
        return "kainengoverlook".to_string();
    }
    if name == "ankka" || name == "xunlaijadejunkyard" {
        return "xunlaijadejunkyard".to_string();
    }
    if name == "dragonvoid" || name == "harvesttemple" || name == "harvesttemplecm" {
        return "harvesttemple".to_string();
    }
    if name == "thevoiceandtheclaw"
        || name == "voiceandclaw"
        || name == "voiceandclawofthefallen"
        || name == "voiceofthefallen"
        || name == "clawofthefallen"
    {
        return "voiceandclaw".to_string();
    }
    if name == "dagda" || name == "cosmicobservatory" {
        return "cosmicobservatory".to_string();
    }
    if name == "cerus" || name == "templeoffebe" {
        return "templeoffebe".to_string();
    }
    if name == "desminaescort" || name == "riverofsouls" {
        return "riverofsouls".to_string();
    }
    // Prototype Watchknights (Old Lion's Court)
    if name == "prototypevermilion" || name == "prototypeindigo" || name == "prototypegold" {
        return "oldlionscourt".to_string();
    }
    name
}

fn encounter_type(log: &UploadRecord) -> &'static str {
    let boss = log.boss_name.as_deref().unwrap_or("");
    if boss.is_empty() {
        return "raid";
    }
    if log.is_convergence == Some(true) {
        return "convergence";
    }
    let c = clean(boss);
    // Vloxx has BOTH a Strike (Nexus of Eternity) and a Convergence variant.
    // Only the Convergence is a convergence — the strike must fall through to
    // the strike default below. `is_convergence` above already handles the
    // convergence case.
    if ["sorrow", "demonknight", "dreadwing", "hellsister", "umbriel", "convergenceouternayos"].contains(&c.as_str()) {
        return "convergence";
    }
    if ["greer", "greerthebightbringer", "greertheblightbringer", "decima", "decimathestormsinger", "ura", "urathesteamshrieker", "convergencemountbalrior"].contains(&c.as_str()) {
        if c == "convergencemountbalrior" || log.num_players.unwrap_or(0) > 10 {
            return "convergence";
        }
        return "raid";
    }
    if RAID_BOSSES.contains(&c.as_str()) {
        return "raid";
    }
    if ["captainmaitrin", "maitrin", "horrik"].contains(&c.as_str()) && log.num_players.unwrap_or(0) > 5 {
        return "strike";
    }
    if FRACTAL_BOSSES.contains(&c.as_str()) {
        return "fractal";
    }
    "strike"
}

const RAID_BOSSES: &[&str] = &[
    "valeguardian", "spiritrun", "spiritrace", "spiritwoods", "gorsevalthemultifarious", "gorseval",
    "sabethathesaboteur", "sabetha", "slothasor", "bandittrio", "banditescort", "escort",
    "matthiasgabrel", "matthias", "siegethestronghold", "escorttw", "mcleod", "mcleodthesilent",
    "keepconstruct", "twistedcastle", "xera", "cairntheindomitable", "cairn", "mursaatoverseer",
    "samarog", "deimos", "soullesshorror", "desmina", "riverofsouls", "statuegrenth", "statueofgrenth",
    "statues", "eyeoffate", "eyesoffate", "eyesofjudgment", "eyesofjudgement", "eyes", "brokenking",
    "statueofice", "souleater", "eaterofsouls", "statueofdeath", "dhuum", "conjuredamalgamate",
    "largostwins", "twinlargos", "nikare", "nikarerenut", "nikareandkenut", "qadim", "cardinalsabir",
    "cardinaladina", "qadimthepeerless", "gate", "keyofahdashimgate", "keyofahdashim", "greer",
    "greerthebightbringer", "greertheblightbringer", "decima", "decimathestormsinger", "ura",
    "urathesteamshrieker",
];

const FRACTAL_BOSSES: &[&str] = &[
    "mama", "siaxthecorrupted", "ensolyssoftheendlesstorment", "ensolyssofendlesstorment",
    "skorvaldtheshattered", "artsariiv", "arkk", "aikeeperofthepeak",
    "ai", "kanaxaiscytheofsouls", "kanaxai", "eparchthelonelyking",
    "eparch", "captainmaitrin", "maitrin", "horrik",
    "aetherbladelet", "frizz", "jellyfishbeast", "jellyfish",
    "archdiviner", "thevoice", "deepstonevoice", "moltenberserker",
    "moltenfirestorm", "moltenboss", "moltenfirestormberserker", "chaosanomaly",
    "captaincrowe", "crowe", "shamanlornarr", "elementalsource",
    "jademaw", "bloomhunger", "mossman", "thaumanovaanomaly",
    "thaumanovaboss", "highpriestessamala", "amala", "ravingasura",
    "giganicus", "imbuedshaman", "siegemasterdulfy", "dulfy",
    "rampagingiceelemental", "dredgepowersuit", "rabidiceelemental", "whisperingshadow",
    "solitarythrone",
];

#[cfg(test)]
fn passes_filters(log: &UploadRecord, f: &HistoryFilters) -> bool {
    if log.status == "Uploading" || log.boss_name.is_none() {
        return true;
    }
    if let Some(r) = f.result.as_deref() {
        if r == "success" && log.success != Some(true) {
            return false;
        }
        if r == "failure" && log.success != Some(false) {
            return false;
        }
    }
    if let Some(b) = f.boss.as_deref() {
        if b != "all" {
            let key = clean(&log.boss_name.clone().unwrap_or_default());
            if key != *b {
                return false;
            }
        }
    }
    if let Some(m) = f.cm_mode.as_deref() {
        match m {
            "cm" => {
                // CM only (exclude LCM) — matches the Analytics mode filter.
                if log.is_cm != Some(true) || log.is_lcm == Some(true) {
                    return false;
                }
            }
            "lcm" => {
                if log.is_lcm != Some(true) {
                    return false;
                }
            }
            "normal" => {
                if log.is_cm == Some(true) || log.is_lcm == Some(true) || log.is_quick_play == Some(true) {
                    return false;
                }
            }
            "quickplay" => {
                if log.is_quick_play != Some(true) {
                    return false;
                }
            }
            _ => {}
        }
    }
    // Type filter
    if let Some(t) = f.encounter_type.as_deref() {
        if t != "all" {
            let enc = encounter_type(log);
            if enc != t {
                return false;
            }
        }
    }
    // Rank filter
    if let Some(vr) = f.vl_rank.as_deref() {
        if vr != "all" {
            let ranks = log.vl_rank.clone().unwrap_or_default();
            if vr == "none" && !ranks.is_empty() {
                return false;
            }
            if vr == "any" && ranks.is_empty() {
                return false;
            }
            if vr != "none" && vr != "any" && !ranks.iter().any(|r| r == vr) {
                return false;
            }
        }
    }
            if let Some(want) = f.profession {
        let kind = f.profession_kind.as_deref().unwrap_or("core");
        let has = log.players.as_ref().map(|ps| {
            ps.iter().any(|p| {
                if kind == "spec" {
                    p.elite_spec == want as u32
                } else {
                    p.profession == want as u32
                }
            })
        }).unwrap_or(false);
        if !has {
            return false;
        }
    }
if f.has_notes == Some(true) {
        if log.notes.is_empty() {
            return false;
        }
    }
    if f.is_favorite == Some(true) && log.is_favorite != Some(true) {
        return false;
    }
    // date range
    if f.date_from.is_some() || f.date_to.is_some() {
        let d = log.timestamp.chars().take(10).collect::<String>();
        if d.is_empty() {
            if f.date_from.is_some() || f.date_to.is_some() {
                // only fail if a bound is set
                if f.date_from.as_deref().map(|s| !s.is_empty()).unwrap_or(false)
                    || f.date_to.as_deref().map(|s| !s.is_empty()).unwrap_or(false)
                {
                    return false;
                }
            }
        } else {
            if let Some(df) = f.date_from.as_deref() {
                if !df.is_empty() && d < df.to_string() {
                    return false;
                }
            }
            if let Some(dt) = f.date_to.as_deref() {
                if !dt.is_empty() && d > dt.to_string() {
                    return false;
                }
            }
        }
    }
    // time range
    if f.time_from.is_some() || f.time_to.is_some() {
        let t_full = log.timestamp.as_str();
        let t = if t_full.len() >= 16 { &t_full[11..16] } else { "" };
        if t.is_empty() {
            if f.time_from.as_deref().map(|s| !s.is_empty()).unwrap_or(false)
                || f.time_to.as_deref().map(|s| !s.is_empty()).unwrap_or(false)
            {
                return false;
            }
        } else {
            if let Some(tf) = f.time_from.as_deref() {
                if !tf.is_empty() && t < tf {
                    return false;
                }
            }
            if let Some(tt) = f.time_to.as_deref() {
                if !tt.is_empty() && t > tt {
                    return false;
                }
            }
        }
    }
    if let Some(q) = f.search.as_deref() {
        let q = q.trim().to_lowercase();
        if !q.is_empty() {
            let boss_match = log.boss_name.as_deref().map(|b| b.to_lowercase().contains(&q)).unwrap_or(false);
            let player_match = log.players.as_ref().map(|ps| {
                ps.iter().any(|p| p.display_name.to_lowercase().contains(&q) || p.account.to_lowercase().contains(&q))
            }).unwrap_or(false);
            if !boss_match && !player_match {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uploader::UploadRecord;

    fn rec(is_cm: Option<bool>, is_lcm: Option<bool>) -> UploadRecord {
        UploadRecord {
            file_name: "x.evtc".into(),
            file_path: "x".into(),
            timestamp: "2026-01-01 00:00:00".into(),
            status: "Completed".into(),
            boss_name: Some("Ura".into()),
            is_cm,
            is_lcm,
            ..Default::default()
        }
    }

    fn filters(cm: &str) -> HistoryFilters {
        HistoryFilters {
            cm_mode: Some(cm.into()),
            ..Default::default()
        }
    }

    #[test]
    fn cm_filter_excludes_lcm() {
        // CM-only log passes the CM filter.
        assert!(passes_filters(&rec(Some(true), Some(false)), &filters("cm")));
        // LCM log does NOT pass the CM filter (CM = CM-only).
        assert!(!passes_filters(&rec(Some(true), Some(true)), &filters("cm")));
        // Normal log does not pass.
        assert!(!passes_filters(&rec(Some(false), Some(false)), &filters("cm")));
    }

    #[test]
    fn lcm_filter_is_strict() {
        assert!(passes_filters(&rec(Some(true), Some(true)), &filters("lcm")));
        assert!(!passes_filters(&rec(Some(true), Some(false)), &filters("lcm")));
        assert!(!passes_filters(&rec(Some(false), Some(false)), &filters("lcm")));
    }

    #[test]
        fn vloxx_strike_is_strike_convergence_is_convergence() {
            // Vloxx (Nexus of Eternity) strike: is_convergence = false → strike.
            let mut strike = rec(Some(true), Some(false));
            strike.boss_name = Some("Vloxx".into());
            strike.is_convergence = Some(false);
            assert_eq!(encounter_type(&strike), "strike");

            // Vloxx convergence: is_convergence = true → convergence.
            let mut conv = rec(Some(true), Some(false));
            conv.boss_name = Some("Vloxx".into());
            conv.is_convergence = Some(true);
            assert_eq!(encounter_type(&conv), "convergence");
        }

        fn player(name: &str, account: &str, profession: u32, elite_spec: u32) -> crate::uploader::PlayerInfo {
            crate::uploader::PlayerInfo {
                display_name: name.into(),
                account: account.into(),
                profession,
                elite_spec,
                subgroup: 0,
                role: "DPS".into(),
                dps: None,
                cleave_dps: None,
            }
        }

        fn note(text: &str) -> crate::uploader::LogNote {
            crate::uploader::LogNote {
                id: format!("note-{text}"),
                text: text.into(),
                created_at: "2026-01-01T00:00:00Z".into(),
            }
        }

        fn log(
            path: &str,
            timestamp: &str,
            boss: Option<&str>,
            is_cm: Option<bool>,
            is_lcm: Option<bool>,
        ) -> UploadRecord {
            UploadRecord {
                file_name: path.rsplit(['/', '\\']).next().unwrap_or(path).into(),
                file_path: path.into(),
                timestamp: timestamp.into(),
                status: "Completed".into(),
                boss_name: boss.map(str::to_string),
                success: Some(true),
                is_cm,
                is_lcm,
                ..Default::default()
            }
        }

        fn fixture() -> Vec<UploadRecord> {
            let mut ura_cm = log(
                "C:/logs/ura_cm.zevtc",
                "2026-01-01 10:00:00",
                Some("Ura"),
                Some(true),
                Some(false),
            );
            ura_cm.num_players = Some(10);
            ura_cm.players = Some(vec![
                player("Ana", "Ana.1", 5, 0),
                player("Bla", "Bla.2", 5, 12345),
            ]);
            ura_cm.notes = vec![note("first clear")];
            ura_cm.is_favorite = Some(true);
            ura_cm.vl_rank = Some(vec!["VL Rank 1".into()]);

            let mut ura_lcm = log(
                "C:/logs/ura_lcm.zevtc",
                "2026-01-01 11:30:00",
                Some("Ura"),
                Some(true),
                Some(true),
            );
            ura_lcm.num_players = Some(5);
            ura_lcm.success = Some(false);
            ura_lcm.players = Some(vec![player("Cy", "Cy.3", 5, 0)]);

            let mut mama = log(
                "C:/logs/mama.zevtc",
                "2026-01-02 09:15:00",
                Some("Mama"),
                Some(true),
                Some(false),
            );
            mama.num_players = Some(10);
            mama.players = Some(vec![player("Dan", "Dan.4", 5, 0)]);
            mama.vl_rank = Some(vec!["VL Rank 2".into()]);

            let mut vloxx_conv = log(
                "C:/logs/vloxx_conv.zevtc",
                "2026-01-03 20:00:00",
                Some("Vloxx"),
                Some(true),
                Some(false),
            );
            vloxx_conv.is_convergence = Some(true);
            vloxx_conv.num_players = Some(10);
            vloxx_conv.notes = vec![note("convergence")];
            vloxx_conv.is_favorite = Some(true);
            vloxx_conv.vl_rank = Some(vec!["VL Rank 1".into()]);

            let vloxx_strike = log(
                "C:/logs/vloxx_strike.zevtc",
                "2026-01-03 21:00:00",
                Some("Vloxx"),
                Some(true),
                Some(false),
            );

            let greer_raid = log(
                "C:/logs/greer_raid.zevtc",
                "2026-01-04 12:00:00",
                Some("Greer"),
                Some(true),
                Some(false),
            );
            let mut greer_conv = greer_raid.clone();
            greer_conv.file_path = "C:/logs/greer_conv.zevtc".into();
            greer_conv.timestamp = "2026-01-04 13:00:00".into();
            greer_conv.num_players = Some(10);

            let cerus = log(
                "C:/logs/cerus.zevtc",
                "2026-01-05 08:00:00",
                Some("Cerus"),
                Some(true),
                Some(false),
            );
            let temple_febe = log(
                "C:/logs/temple_febe.zevtc",
                "2026-01-05 09:00:00",
                Some("Temple of Febe"),
                Some(true),
                Some(false),
            );

            let old_lions = log(
                "C:/logs/old_lions.zevtc",
                "2026-01-05 10:00:00",
                Some("Prototype Watchknights"),
                Some(true),
                Some(false),
            );

            let mut quick_ura = log(
                "C:/logs/quick_ura.zevtc",
                "2026-01-06 18:00:00",
                Some("Ura"),
                Some(false),
                Some(false),
            );
            quick_ura.is_quick_play = Some(true);
            quick_ura.num_players = Some(5);

            let mut prof_mama = log(
                "C:/logs/prof_mama.zevtc",
                "2026-01-07 12:00:00",
                Some("Mama"),
                Some(true),
                Some(false),
            );
            prof_mama.num_players = Some(5);
            prof_mama.players = Some(vec![
                player("Eve", "Eve.5", 5, 0),
                player("Fay", "Fay.6", 5, 12345),
            ]);
            prof_mama.notes = vec![note("spec check")];

            let mut spec_only_mama = log(
                "C:/logs/spec_only_mama.zevtc",
                "2026-01-07 12:30:00",
                Some("Mama"),
                Some(true),
                Some(false),
            );
            spec_only_mama.num_players = Some(5);
            spec_only_mama.players = Some(vec![player("Gus", "Gus.7", 5, 12345)]);

            let mut search_log = log(
                "C:/logs/boneskinner.zevtc",
                "2026-01-08 13:00:00",
                Some("Boneskinner"),
                Some(true),
                Some(false),
            );
            search_log.players = Some(vec![player("Zephyr", "Zephyr.123", 5, 0)]);

            let late_log = log(
                "C:/logs/kodan.zevtc",
                "2026-02-01 23:59:00",
                Some("Kodan Brothers"),
                Some(true),
                Some(false),
            );

            let mut tie_a = log(
                "C:/logs/tie_a.zevtc",
                "2026-01-09 12:00:00",
                Some("Mama"),
                Some(true),
                Some(false),
            );
            let mut tie_b = log(
                "C:/logs/tie_b.zevtc",
                "2026-01-09 12:00:00",
                Some("Boneskinner"),
                Some(true),
                Some(false),
            );
            tie_a.num_players = Some(5);
            tie_b.num_players = Some(5);

            let mut null_boss = log(
                "C:/logs/null_boss.zevtc",
                "2026-01-10 00:00:00",
                None,
                Some(true),
                Some(false),
            );
            null_boss.status = "Processing".into();

            let mut uploading = log(
                "C:/logs/uploading.zevtc",
                "2026-01-10 01:00:00",
                Some("Ura"),
                Some(true),
                Some(false),
            );
            uploading.status = "Uploading".into();

            vec![
                ura_cm,
                ura_lcm,
                mama,
                vloxx_conv,
                vloxx_strike,
                greer_raid,
                greer_conv,
                cerus,
                temple_febe,
                old_lions,
                quick_ura,
                prof_mama,
                spec_only_mama,
                search_log,
                late_log,
                tie_a,
                tie_b,
                null_boss,
                uploading,
            ]
        }

        fn test_db() -> rusqlite::Connection {
            let conn = rusqlite::Connection::open_in_memory().unwrap();
            crate::db::init_schema(&conn).unwrap();
            conn
        }

        fn insert_all(conn: &rusqlite::Connection, records: &[UploadRecord]) {
            for record in records {
                crate::db::insert_record_pub(conn, record).unwrap();
            }
        }

        fn db_records(conn: &rusqlite::Connection) -> Vec<UploadRecord> {
            let mut stmt = conn
                .prepare(&format!("SELECT {HISTORY_COLUMNS} FROM history"))
                .unwrap();
            let rows = stmt.query_map([], row_to_upload_record).unwrap();
            rows.filter_map(|row| row.ok()).collect()
        }

        fn page_paths(
            conn: &rusqlite::Connection,
            filters: &HistoryFilters,
            page: usize,
            limit: usize,
        ) -> (Vec<String>, usize) {
            let page_result = query_filtered_conn(conn, filters, page, limit).unwrap();
            (
                page_result.rows.into_iter().map(|r| r.file_path).collect(),
                page_result.total,
            )
        }

        fn expected_page(
            records: &[UploadRecord],
            filters: &HistoryFilters,
            page: usize,
            limit: usize,
        ) -> (Vec<String>, usize) {
            let mut filtered: Vec<&UploadRecord> = records
                .iter()
                .filter(|record| passes_filters(record, filters))
                .collect();
            filtered.sort_by(|a, b| {
                b.timestamp
                    .cmp(&a.timestamp)
                    .then_with(|| b.file_path.cmp(&a.file_path))
            });
            let total = filtered.len();
                        let start = (page * limit).min(total);
                        let end = (start + limit).min(total);
            let rows = filtered[start..end]
                .iter()
                .map(|record| record.file_path.clone())
                .collect();
            (rows, total)
        }

        fn default_filters() -> HistoryFilters {
                HistoryFilters::default()
            }

        #[test]
        fn sql_pages_match_rust_filter_oracle() {
            let conn = test_db();
            let records = fixture();
            insert_all(&conn, &records);
            let stored = db_records(&conn);
            assert_eq!(stored.len(), records.len());

            let cases: Vec<(&'static str, HistoryFilters)> = vec![
                ("all", default_filters()),
                ("success", HistoryFilters { result: Some("success".into()), ..default_filters() }),
                ("failure", HistoryFilters { result: Some("failure".into()), ..default_filters() }),
                ("cm", HistoryFilters { cm_mode: Some("cm".into()), ..default_filters() }),
                ("lcm", HistoryFilters { cm_mode: Some("lcm".into()), ..default_filters() }),
                ("normal", HistoryFilters { cm_mode: Some("normal".into()), ..default_filters() }),
                ("quickplay", HistoryFilters { cm_mode: Some("quickplay".into()), ..default_filters() }),
                ("boss_ura", HistoryFilters { boss: Some("ura".into()), ..default_filters() }),
                ("boss_alias", HistoryFilters { boss: Some("templeoffebe".into()), ..default_filters() }),
                ("boss_none", HistoryFilters { boss: Some("no-such-boss".into()), ..default_filters() }),
                ("type_raid", HistoryFilters { encounter_type: Some("raid".into()), ..default_filters() }),
                ("type_strike", HistoryFilters { encounter_type: Some("strike".into()), ..default_filters() }),
                ("type_fractal", HistoryFilters { encounter_type: Some("fractal".into()), ..default_filters() }),
                ("type_convergence", HistoryFilters { encounter_type: Some("convergence".into()), ..default_filters() }),
                ("rank_none", HistoryFilters { vl_rank: Some("none".into()), ..default_filters() }),
                ("rank_any", HistoryFilters { vl_rank: Some("any".into()), ..default_filters() }),
                ("rank_1", HistoryFilters { vl_rank: Some("VL Rank 1".into()), ..default_filters() }),
                ("rank_missing", HistoryFilters { vl_rank: Some("No Such Rank".into()), ..default_filters() }),
                ("profession_core", HistoryFilters { profession: Some(5), profession_kind: Some("core".into()), ..default_filters() }),
                ("profession_spec", HistoryFilters { profession: Some(12345), profession_kind: Some("spec".into()), ..default_filters() }),
                ("notes", HistoryFilters { has_notes: Some(true), ..default_filters() }),
                ("favorite", HistoryFilters { is_favorite: Some(true), ..default_filters() }),
                ("date_from", HistoryFilters { date_from: Some("2026-01-02".into()), ..default_filters() }),
                ("date_to", HistoryFilters { date_to: Some("2026-01-03".into()), ..default_filters() }),
                ("time_range", HistoryFilters { time_from: Some("09:00".into()), time_to: Some("13:00".into()), ..default_filters() }),
                ("search_boss", HistoryFilters { search: Some("ura".into()), ..default_filters() }),
                ("search_player", HistoryFilters { search: Some("zephyr".into()), ..default_filters() }),
                ("search_wildcard", HistoryFilters { search: Some("%".into()), ..default_filters() }),
                (
                    "cm_plus_boss",
                    HistoryFilters { cm_mode: Some("cm".into()), boss: Some("ura".into()), ..default_filters() },
                ),
                (
                    "convergence_plus_vloxx",
                    HistoryFilters { encounter_type: Some("convergence".into()), boss: Some("vloxx".into()), ..default_filters() },
                ),
                (
                    "fractal_plus_rank",
                    HistoryFilters { encounter_type: Some("fractal".into()), vl_rank: Some("VL Rank 2".into()), ..default_filters() },
                ),
                (
                    "profession_plus_boss",
                    HistoryFilters { profession: Some(5), profession_kind: Some("core".into()), boss: Some("ura".into()), ..default_filters() },
                ),
            ];

            for (name, filters) in &cases {
                for page in [0usize, 1, 2, 3] {
                    for limit in [1usize, 3, 25] {
                        let got = page_paths(&conn, filters, page, limit);
                        let want = expected_page(&records, filters, page, limit);
                        assert_eq!(
                            got,
                            want,
                            "filter={name} page={page} limit={limit}\ngot={got:?}\nwant={want:?}"
                        );
                    }
                }
            }
        }

        #[test]
                fn old_schema_gets_derived_columns_and_backfill() {
                    let conn = rusqlite::Connection::open_in_memory().unwrap();
                    // Pre-keys schema: every column that existed before boss_key/encounter_type were added.
                    conn.execute_batch(
                        "CREATE TABLE history (
                            file_path        TEXT PRIMARY KEY,
                            file_name        TEXT NOT NULL,
                            timestamp        TEXT,
                            status           TEXT,
                            stage            TEXT,
                            url              TEXT,
                            boss_name        TEXT,
                            success          INTEGER,
                            duration         REAL,
                            is_cm            INTEGER,
                            cm_verified      INTEGER,
                            is_lcm           INTEGER,
                            is_quick_play    INTEGER,
                            num_players      INTEGER,
                            players          TEXT,
                            error_msg        TEXT,
                            boss_hp_left     REAL,
                            ca_arms          TEXT,
                            twin_largos      TEXT,
                            eyes             TEXT,
                            voice_claw       TEXT,
                            aetherblade      TEXT,
                            old_lions_court  TEXT,
                            diagnostics      TEXT,
                            is_convergence   INTEGER,
                            kaineng_phases   TEXT,
                            ura_health_regen TEXT,
                            is_wvw           INTEGER,
                            wvw_enemy_count  INTEGER,
                            recorded_account TEXT,
                            recorded_at      TEXT,
                            boss_duration    REAL,
                            group_dps        REAL,
                            is_story         INTEGER,
                            map_id           INTEGER,
                            notes            TEXT,
                            wingman_status   TEXT,
                            wingman_account  TEXT,
                            discord_pending  INTEGER,
                            ei_done          INTEGER,
                            upload_done      INTEGER,
                            vl_rank          TEXT,
                            boss_icon        TEXT,
                            instance_name    TEXT,
                            bosses_hp        TEXT,
                            bosses_phases    TEXT,
                            local_fallback   INTEGER DEFAULT 0,
                            dragonvoid_add_evidence TEXT,
                            cerus_empowered_stacks INTEGER,
                            is_favorite      INTEGER,
                            cm_source        TEXT,
                            lcm_source       TEXT,
                            qp_source        TEXT
                        );
                        INSERT INTO history
                            (file_path, file_name, timestamp, status, boss_name, is_cm, num_players, is_favorite)
                        VALUES ('old.zevtc', 'old.zevtc', '2026-01-10 00:00:00', 'Completed', 'Ura', 1, 10, 0);",
                    )
                    .unwrap();

                    crate::db::init_schema(&conn).unwrap();

                    let (key, kind): (Option<String>, Option<String>) = conn
                        .query_row("SELECT boss_key, encounter_type FROM history", [], |row| {
                            Ok((row.get(0)?, row.get(1)?))
                        })
                        .unwrap();
                    assert_eq!(key.as_deref(), Some("ura"));
                    assert_eq!(kind.as_deref(), Some("raid"));

                    let marker: String = conn
                        .query_row(
                            "SELECT value FROM history_meta WHERE key = 'history_derived_v1'",
                            [],
                            |row| row.get(0),
                        )
                        .unwrap();
                    assert_eq!(marker, "1");
                }

        #[test]
        fn insert_writes_derived_keys() {
            let conn = test_db();
            let record = log(
                "C:/logs/temple_febe_insert.zevtc",
                "2026-03-01 12:00:00",
                Some("Temple of Febe"),
                Some(true),
                Some(false),
            );
            crate::db::insert_record_pub(&conn, &record).unwrap();

            let (key, kind): (String, String) = conn
                .query_row(
                    "SELECT boss_key, encounter_type FROM history WHERE file_path = ?1",
                    [&record.file_path],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(key, "templeoffebe");
            assert_eq!(kind, "strike");
        }

        #[test]
        fn fractal_list_matches_uploader_allowlist() {
            let server: std::collections::HashSet<&str> = FRACTAL_BOSSES.iter().copied().collect();
            let uploader: std::collections::HashSet<&str> =
                crate::uploader::FRACTAL_BOSS_NAMES.iter().copied().collect();
            assert_eq!(server, uploader);
        }

        #[test]
        fn previously_missing_fractals_classify_as_fractal() {
            for boss in [
                "moltenberserker",
                "moltenfirestorm",
                "moltenboss",
                "moltenfirestormberserker",
                "chaosanomaly",
                "captaincrowe",
                "crowe",
                "shamanlornarr",
                "elementalsource",
                "jademaw",
                "bloomhunger",
                "mossman",
                "thaumanovaanomaly",
                "thaumanovaboss",
                "highpriestessamala",
                "amala",
                "ravingasura",
                "giganicus",
                "imbuedshaman",
                "siegemasterdulfy",
                "dulfy",
                "rampagingiceelemental",
                "dredgepowersuit",
                "rabidiceelemental",
                "whisperingshadow",
                "solitarythrone",
            ] {
                let r = log(
                    "C:/logs/fractal_check.zevtc",
                    "2026-01-05 00:00:00",
                    Some(boss),
                    Some(true),
                    Some(false),
                );
                assert_eq!(encounter_type(&r), "fractal", "{boss}");
            }
        }

        #[test]
        fn reclassify_history_derived_fixes_ura_and_fractal_misclassifications() {
            let conn = test_db();
            let molten = log(
                "C:/logs/molten_boss.zevtc",
                "2026-01-01 00:00:00",
                Some("Molten Boss"),
                Some(true),
                Some(false),
            );
            let raving = log(
                "C:/logs/raving_asura.zevtc",
                "2026-01-03 00:00:00",
                Some("Raving Asura"),
                Some(true),
                Some(false),
            );
            let ura = log(
                "C:/logs/ura.zevtc",
                "2026-01-04 00:00:00",
                Some("Ura the Steamshrieker"),
                Some(true),
                Some(false),
            );
            let strike = log(
                "C:/logs/boneskinner.zevtc",
                "2026-01-02 00:00:00",
                Some("Boneskinner"),
                Some(true),
                Some(false),
            );
            for record in [&molten, &raving, &ura, &strike] {
                crate::db::insert_record_pub(&conn, record).unwrap();
            }

            // Simulate rows written before the fixes: Molten Boss stored as a
            // Strike, and Raving Asura collapsed into the Ura key.
            conn.execute(
                "UPDATE history SET encounter_type = 'strike' WHERE file_path = ?1",
                [&molten.file_path],
            )
            .unwrap();
            conn.execute(
                "UPDATE history SET boss_key = 'ura', encounter_type = 'raid' WHERE file_path = ?1",
                [&raving.file_path],
            )
            .unwrap();

            let changed = crate::history_filter::reclassify_history_derived(&conn).unwrap();
            assert_eq!(changed, 2);

            let kind: String = conn
                .query_row(
                    "SELECT encounter_type FROM history WHERE file_path = ?1",
                    [&molten.file_path],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(kind, "fractal");

            let (key, kind): (String, String) = conn
                .query_row(
                    "SELECT boss_key, encounter_type FROM history WHERE file_path = ?1",
                    [&raving.file_path],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(key, "ravingasura");
            assert_eq!(kind, "fractal");

            let (key, kind): (String, String) = conn
                .query_row(
                    "SELECT boss_key, encounter_type FROM history WHERE file_path = ?1",
                    [&ura.file_path],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(key, "ura");
            assert_eq!(kind, "raid");

            let strike_kind: String = conn
                .query_row(
                    "SELECT encounter_type FROM history WHERE file_path = ?1",
                    [&strike.file_path],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(strike_kind, "strike");
        }

        #[test]
        fn init_schema_upgraded_db_applies_reclassification_once() {
            let conn = test_db();

            // Simulate a database from a build that had the v1 marker but not v2.
            conn.execute(
                "DELETE FROM history_meta WHERE key = 'history_derived_v2'",
                [],
            )
            .unwrap();

            let ura = log(
                "C:/logs/upgrade_ura.zevtc",
                "2026-02-01 00:00:00",
                Some("Ura"),
                Some(true),
                Some(false),
            );
            crate::db::insert_record_pub(&conn, &ura).unwrap();
            conn.execute(
                "UPDATE history SET encounter_type = 'strike' WHERE file_path = ?1",
                [&ura.file_path],
            )
            .unwrap();

            crate::db::init_schema(&conn).unwrap();

            let kind: String = conn
                .query_row(
                    "SELECT encounter_type FROM history WHERE file_path = ?1",
                    [&ura.file_path],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(kind, "raid");

            let marker: String = conn
                .query_row(
                    "SELECT value FROM history_meta WHERE key = 'history_derived_v2'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(marker, "1");

            // The v2 marker is one-time: a row misclassified after the migration
            // is left alone until a future migration uses a new marker.
            let boneskinner = log(
                "C:/logs/upgrade_strike.zevtc",
                "2026-02-02 00:00:00",
                Some("Boneskinner"),
                Some(true),
                Some(false),
            );
            crate::db::insert_record_pub(&conn, &boneskinner).unwrap();
            conn.execute(
                "UPDATE history SET encounter_type = 'fractal' WHERE file_path = ?1",
                [&boneskinner.file_path],
            )
            .unwrap();

            crate::db::init_schema(&conn).unwrap();

            let stale: String = conn
                .query_row(
                    "SELECT encounter_type FROM history WHERE file_path = ?1",
                    [&boneskinner.file_path],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(stale, "fractal");
        }
    }
