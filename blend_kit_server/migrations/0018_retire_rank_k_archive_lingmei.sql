-- 固定使用捣固 CSR。历史配方、实测值和煤库化验字段继续保留。
DELETE FROM app_settings WHERE key = 'rank_interaction_k';

-- 煤库基线已归档该矿，修正仍启用此煤的旧偏好，仅改该煤的开关。
UPDATE web_user_state
SET coal_prefs = jsonb_set(coal_prefs, '{灵煤,enabled}', 'false'::jsonb), version = version + 1, updated_at = now()
WHERE coal_prefs #> '{灵煤,enabled}' = 'true'::jsonb;
