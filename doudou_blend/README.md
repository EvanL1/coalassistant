# 豆哥配煤 · 前端

React 19 + TypeScript + Vite，对接 `blend_kit_server` 的同源 `/api` 接口。

## 开发

```bash
npm install
npm run dev     # Vite :1420, /api 代理到本地 blend_kit_server (:3000)
```

需要同时在 `blend_kit_server/` 跑起服务端，否则 `/api` 请求会失败。

## 检查

```bash
npm test                # vitest
npm run build           # tsc && vite build → dist/
npm run check:data      # master 数据自检
npm run check:consistency
```

## Windows 离线工作台

安装 Windows x64 安装包后，打开「豆哥配煤」。首次打开会将内置煤库写入本机 SQLite，窗口底部显示实际文件路径。

- **煤炭数据库**　双击煤行可编辑化验、出厂价和运费，点「保存修改」写入数据库。也可以用 SQLite 编辑器打开同一路径，编辑 `coals` 表后提交，再回程序点「刷新」。空值表示缺少该项化验或报价。灵煤已永久停用。
- **配煤计算**　填合同和采购量，勾选本单候选煤，选基准估价或实际报价。按「求最低成本」求解，或填写铲数后按「按铲数验算」。实价以本机已录入的出厂价和运费计算，离线估价显示所用基准报价的最近日期。
- **配方对比**　在同一价格口径下依次求最低成本、按铲数验算，即可查看每吨差额、整单差额与逐项指标。
- **煤样检测记录**　按分析编号查看各批次的 S、Rran 和 Rmax。编辑来煤时选择实际使用的批次。缺少同批 Rran 或 S 的煤仍可参配，配方岩相显示「待实测」。
- **打开数据库**　可选择另一份本地煤库。程序会直接编辑选中的 SQLite 文件，并在下次启动时继续使用它。

Windows 构建需要 Node 22+、Rust、MSVC C++ 生成工具和 Tauri CLI 2。从本目录运行：

```powershell
npm ci
cargo install tauri-cli --version "^2" --locked
cargo tauri build --bundles nsis
```

安装程序在 `src-tauri/target/release/bundle/nsis/`。构建机需能取得 WebView2 离线安装组件，交付的安装包已将其嵌入。运行 `cargo tauri dev` 可打开开发版，进入 `src-tauri/` 运行 `cargo test --locked` 可检查本地存储。
