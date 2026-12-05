import { useEffect, useRef, useState } from "react";
import { invoke, read } from "./api";
import type { Snapshot } from "./types";
import { AssayTable, type AssaySummary } from "../AssayTable";
import { CoalGrid } from "./CoalGrid";
import { Planner } from "./Planner";
import "./Workspace.css";

const loadAssays = () => invoke<AssaySummary[]>("coal_assays");

const pages = ["煤炭数据库", "配煤计算"] as const;
type Page = (typeof pages)[number];

export default function Workspace() {
  const [page, setPage] = useState<Page>("煤炭数据库");
  const [data, setData] = useState<Snapshot | null>(null);
  const [busy, setBusy] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [epoch, reset] = useState(0);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const lock = useRef(false);
  const action = async (work: () => Promise<void>, done?: string) => {
    if (lock.current) return false;
    lock.current = true;
    setBusy(true); setError(""); setMessage("");
    try {
      await work(); if (done) setMessage(done); return true;
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err)); return false;
    } finally { lock.current = false; setBusy(false); }
  };
  const latest = async () => {
    const snapshot = await read(); setData(snapshot); return snapshot;
  };
  const refresh = async () => { await latest(); };
  useEffect(() => {
    let mounted = true;
    void read().then(snapshot => { if (mounted) setData(snapshot); }).catch(err => {
      if (mounted) setError(err instanceof Error ? err.message : String(err));
    });
    return () => { mounted = false; };
  }, []);
  useEffect(() => {
    if (!dirty) return;
    const warn = (event: BeforeUnloadEvent) => { event.preventDefault(); event.returnValue = ""; };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);
  const go = (next: Page) => {
    if (dirty || busy) return;
    setError(""); setMessage(""); setPage(next);
  };
  const open = async () => {
    const snapshot = await invoke<Snapshot | null>("open_database");
    if (!snapshot) return;
    setData(snapshot); reset(n => n + 1); setPage("煤炭数据库"); setMessage("已打开数据库");
  };
  return <main className="dt-app">
    <header className="dt-top"><div className="dt-brand"><span className="dt-icon" aria-hidden="true"><i/><i/><i/></span><h1>豆哥配煤</h1></div>
      <div className="dt-file-actions"><button disabled={busy || dirty} onClick={() => void action(open)}>打开数据库…</button></div>
    </header>
    <nav className="dt-tabs" aria-label="工作区">{pages.map(p => <button key={p} aria-current={p === page ? "page" : undefined}
      disabled={dirty || busy} onClick={() => go(p)}>{p}</button>)}</nav>
    {error && <div role="alert" className="dt-error"><span>{error}</span><button aria-label="关闭提示" onClick={() => setError("")}>×</button></div>}
    {data ? <div className="dt-pages" key={epoch}>
      <section aria-label="煤炭数据库" className="dt-pane" hidden={page !== pages[0]}>
        <AssayTable load={loadAssays} />
        <CoalGrid rows={data.coals} assays={data.assays} busy={busy} action={action} refresh={refresh} onDirty={setDirty}/>
      </section>
      <section aria-label="配煤计算" className="dt-pane" hidden={page !== pages[1]}>
        <Planner data={data} busy={busy} action={action} refresh={refresh} latest={latest} dirty={setDirty} onEdit={() => go("煤炭数据库")}/>
      </section>
    </div> : <div className="dt-loading">{!error ? "正在打开本地数据库…" : <button disabled={busy} onClick={() => void action(refresh)}>重新读取数据库</button>}</div>}
    <footer className="dt-status"><span role="status">{busy ? "处理中…" : dirty ? "有待保存的修改" : message || "就绪"}</span>
      <span className="dt-path" title={data?.path}>数据库　{data?.path ?? "—"}</span></footer>
  </main>;
}
