-- 用户状态的版本号: 线上所有登录者共用一行, 写回是整份快照. 每次写入加一;
-- 前端写回时带上自己最后看到的版本号, 对不上 (期间别人先写了) 服务端拒收 (409),
-- 不再靠"先拉一次再写"去比, 拉与写之间的窗口就此堵上.
-- 已有的行从 1 起; 0 专指"这一行还不存在".
ALTER TABLE web_user_state ADD COLUMN IF NOT EXISTS version BIGINT NOT NULL DEFAULT 1;
