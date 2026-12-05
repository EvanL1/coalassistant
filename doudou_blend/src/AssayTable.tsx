import { useEffect, useState } from "react";
import { errorMessage } from "./http";

export interface AssaySummary {
  analysis_id: string;
  sample_name: string;
  sample_date: string;
  coal_use: string;
  petro_sd: number | null;
  rran: number | null;
  rmax: number | null;
}

export function AssayTable({ load }: { load: () => Promise<AssaySummary[]> }) {
  const [open, setOpen] = useState(false);
  const [rows, setRows] = useState<AssaySummary[] | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    if (!open) return;
    let active = true;
    setRows(null);
    setError("");
    load().then(value => { if (active) setRows(value); })
      .catch(reason => { if (active) setError(errorMessage(reason)); });
    return () => { active = false; };
  }, [open, load]);
  return <details onToggle={e => setOpen(e.currentTarget.open)}>
    <summary>煤样检测记录</summary>
    {open && (error ? <p role="alert">{error}</p> : rows === null ? <p>正在读取检测记录…</p>
      : rows.length === 0 ? <p>当前数据库没有检测记录。</p>
      : <div style={{ overflow: "auto", maxHeight: "45vh" }}>
        <table className="dt-grid" style={{ whiteSpace: "nowrap", width: "100%", textAlign: "left" }}>
          <thead><tr>{["送检煤样", "配煤用途", "收样日期", "分析编号", "标准差 S", "平均随机反射率 Rran (%)", "最大反射率 Rmax (%)"].map(h => <th key={h}>{h}</th>)}</tr></thead>
          <tbody>{rows.map(r => <tr key={r.analysis_id}><td>{r.sample_name}</td><td>{r.coal_use}</td>
            <td>{r.sample_date}</td><td>{r.analysis_id}</td><td>{r.petro_sd?.toFixed(3) ?? "—"}</td>
            <td>{r.rran?.toFixed(3) ?? "—"}</td><td>{r.rmax?.toFixed(3) ?? "—"}</td></tr>)}</tbody>
        </table>
      </div>)}
  </details>;
}
