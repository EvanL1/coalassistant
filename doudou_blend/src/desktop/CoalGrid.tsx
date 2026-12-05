import { useState } from "react";
import type { AssaySummary } from "../AssayTable";
import { INDICATOR_ORDER } from "../types";
import type { CoalRow } from "./types";
import { invoke } from "./api";

const qualityTitles = { S: "硫 %", A: "灰 %", V: "挥发 %", G: "粘结 G", Y: "胶质 Y", petro: "单煤岩相规格（计价）", CSR: "单煤 CSR", M: "水分 %" };
const prices = [{ key: "fob", title: "出厂价" }, { key: "frt", title: "运费" }] as const;
const metrics = [...INDICATOR_ORDER.map(key => ({ key, title: qualityTitles[key] })), ...prices];
const details = [
  { key: "province", title: "省" }, { key: "city", title: "市" },
  { key: "county", title: "县" }, { key: "form", title: "产品形态" },
] as const;

function newRow(): CoalRow {
  return {
    id: null, name: "", coal_type: null, form: null, province: null, city: null, county: null,
    enabled: true, archived: false, S: null, A: null, V: null, G: null, Y: null, CSR: null, M: null,
    assay_analysis_id: null, petro: null, fob: null, frt: null,
  };
}

interface Props {
  rows: CoalRow[];
  assays: AssaySummary[];
  busy: boolean;
  action: (work: () => Promise<void>, message?: string) => Promise<boolean>;
  refresh: () => Promise<void>;
  onDirty: (value: boolean) => void;
}

export function CoalGrid({ rows, assays, busy, action, refresh, onDirty }: Props) {
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<"all" | "enabled" | "disabled">("all");
  const [selectedId, select] = useState<number | null>(null);
  const [editor, edit] = useState<{ previous: CoalRow | null; row: CoalRow } | null>(null);
  const batches = new Map(assays.map(a => [a.analysis_id, a]));
  const selected = rows.find(r => r.id === selectedId);
  const filtered = rows.filter(r => {
    const matches = [r.name, r.coal_type, r.province, r.city, r.county].some(s => s?.includes(search.trim()));
    return matches && (filter === "all" || (filter === "enabled") === (r.enabled && !r.archived));
  });
  const viewRows = editor && !filtered.some(row => editor.previous && row.id === editor.previous.id)
    ? [editor.row, ...filtered] : filtered;
  const start = (row: CoalRow | null) => {
    if (busy || editor || row?.archived) return;
    edit({ previous: row, row: row ? { ...row } : newRow() });
    select(row?.id ?? null);
    onDirty(true);
  };
  const cancel = () => { edit(null); onDirty(false); };
  const change = (updates: Partial<CoalRow>) => {
    edit(current => current ? { ...current, row: { ...current.row, ...updates } } : null);
  };
  const save = async () => {
    if (!editor) return;
    const { row, previous } = editor;
    await action(async () => {
      const name = row.name.trim();
      if (!name) throw Error("请填写煤名。");
      if (metrics.some(({ key }) => row[key] !== null && (!Number.isFinite(row[key]) || row[key]! < 0))) {
        throw Error("指标与价格需要填写有效的非负数值。");
      }
      await invoke("save_coal", { previous, coal: { ...row, name, assay: batches.get(row.assay_analysis_id ?? "") } });
      cancel();
      await refresh();
    }, "煤库已保存");
  };
  return <>
    <div className="dt-toolbar">
      {editor ? <>
        <button className="dt-primary" disabled={busy} onClick={() => void save()}>保存修改</button>
        <button disabled={busy} onClick={cancel}>取消编辑</button>
        <span className="dt-muted">{editor.previous ? "正在编辑" : "正在新增"} {editor.previous?.name}</span>
      </> : <>
        <button className="dt-primary" disabled={busy} onClick={() => start(null)}>新增煤</button>
        <button disabled={busy || !selected || selected.archived} onClick={() => start(selected ?? null)}>编辑</button>
        <button disabled={busy} onClick={() => void action(refresh, "已重新读取煤库")}>刷新</button>
      </>}
      <div className="dt-spacer" />
      <label className="dt-inline">状态 <select value={filter} disabled={!!editor} onChange={e => setFilter(e.target.value as typeof filter)}>
        <option value="all">全部</option><option value="enabled">已启用</option><option value="disabled">已停用</option>
      </select></label>
      <input className="dt-search" aria-label="搜索煤库" placeholder="搜索煤名、煤种或产地" value={search}
        disabled={!!editor} onChange={e => setSearch(e.target.value)} />
    </div>
    <div className="dt-grid-frame dt-grow">
      <table className="dt-grid dt-coals"><thead><tr>
        <th className="dt-name">煤名</th><th>状态</th><th>煤种</th>
        <th>化验批次</th><th className="dt-num">Rran (%)</th><th className="dt-num">实测标准差</th><th className="dt-num">Rmax (%)</th>
        {metrics.map(m => <th key={m.key} className="dt-num">{m.title}</th>)}
        {details.map(d => <th key={d.key}>{d.title}</th>)}
      </tr></thead><tbody>{viewRows.map(item => {
        const editing = !!editor && item.id === editor.row.id;
        const row = editing ? editor.row : item;
        const batch = batches.get(row.assay_analysis_id ?? "");
        return <tr key={row.id ?? "new"} aria-selected={selectedId === row.id}
          className={editing ? "dt-editing" : row.id === selectedId ? "dt-selected" : ""}
          onClick={() => { if (!editor) select(row.id); }}
          onDoubleClick={() => start(row)}
          onKeyDown={e => {
            if (editing && e.key === "Escape" && !busy) cancel();
            if (editing && e.key === "Enter" && !e.nativeEvent.isComposing && !busy) { e.preventDefault(); void save(); }
          }}>
          <td className="dt-name">{editing ? <input autoFocus aria-label="煤名" value={row.name}
            disabled={busy} onChange={e => change({ name: e.target.value })} /> : row.name}</td>
          <td>{editing ? <select aria-label="煤库状态" value={row.enabled ? "1" : "0"} disabled={busy}
            onChange={e => change({ enabled: e.target.value === "1" })}><option value="1">启用</option><option value="0">停用</option></select>
            : row.archived ? "已归档" : row.enabled ? "启用" : "停用"}</td>
          <td>{editing ? <input aria-label="煤种" value={row.coal_type ?? ""} disabled={busy}
            onChange={e => change({ coal_type: e.target.value || null })} /> : row.coal_type || "—"}</td>
          <td>{editing ? <select aria-label="化验批次" disabled={busy} value={row.assay_analysis_id ?? ""}
            onChange={e => change({ assay_analysis_id: e.target.value || null })}>
            <option value="">未关联</option>
            {row.assay_analysis_id && !batch && <option disabled value={row.assay_analysis_id}>{row.assay_analysis_id}（批次已删除）</option>}
            {assays.map(a => <option key={a.analysis_id} value={a.analysis_id}>{a.sample_name} · {a.sample_date} · {a.analysis_id}</option>)}
          </select> : row.assay_analysis_id ?? "未关联"}</td>
          <td className="dt-num">{batch?.rran ?? "—"}</td><td className="dt-num">{batch?.petro_sd ?? "—"}</td><td className="dt-num">{batch?.rmax ?? "—"}</td>
          {metrics.map(({ key, title }) => <td key={key} className="dt-num">{editing ?
            <input aria-label={title} type="number" min="0" step="any" disabled={busy} value={row[key] ?? ""}
              onChange={e => change({ [key]: e.target.value === "" ? null : Number(e.target.value) })} />
            : row[key] ?? "—"}</td>)}
          {details.map(({ key, title }) => <td key={key}>{editing ?
            <input aria-label={title} disabled={busy} value={row[key] ?? ""} onChange={e => change({ [key]: e.target.value || null })} />
            : row[key] || "—"}</td>)}
        </tr>;
      })}</tbody></table>
      {!viewRows.length && <p className="dt-empty">没有符合条件的煤。</p>}
    </div>
    <div className="dt-footnote"><span>显示 {filtered.length} / {rows.length} 条</span><span>价格、运费单位为元/吨</span></div>
  </>;
}
