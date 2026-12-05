import type { Snapshot } from "./types";

interface DesktopWindow extends Window {
  __TAURI__?: { core: { invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> } };
}

export async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const native = (window as DesktopWindow).__TAURI__?.core;
  if (!native) throw new Error("请从桌面程序打开煤库。");
  return native.invoke<T>(command, args);
}

export const read = () => invoke<Snapshot>("read");
