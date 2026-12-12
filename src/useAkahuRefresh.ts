import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useReadOnly } from "./sync";
import type { AkahuRefreshStatus } from "./types";

/** The native task owns its lifetime; navigation only changes its observers. */
export function useAkahuRefresh() {
  const readOnly = useReadOnly();
  const [status, setStatus] = useState<AkahuRefreshStatus | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requesting = useRef(false);
  const apply = useCallback((next: AkahuRefreshStatus | null) => {
    if (next) setStatus(previous => !previous || next.revision >= previous.revision ? next : previous);
  }, []);

  useEffect(() => {
    if (readOnly) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    // Subscribe before reading the snapshot; revisions reject a late snapshot
    // or command result that predates an event already delivered to this view.
    listen<AkahuRefreshStatus>("akahu-refresh-status", event => {
      if (!disposed) apply(event.payload);
    }).then(async unlisten => {
      if (disposed) { unlisten(); return; }
      stop = unlisten;
      const current = await invoke<AkahuRefreshStatus>("get_akahu_refresh_status");
      if (!disposed) apply(current);
    }).catch(err => { if (!disposed) setError(`Could not read refresh status: ${err}`); });
    return () => { disposed = true; stop?.(); };
  }, [apply, readOnly]);

  const start = useCallback(async (force: boolean) => {
    if (readOnly || requesting.current) return;
    requesting.current = true;
    setStarting(true);
    setError(null);
    try {
      apply(await invoke<AkahuRefreshStatus>("fetch_akahu_balances", { force }));
    } catch (err) {
      setError(String(err));
    } finally {
      requesting.current = false;
      setStarting(false);
    }
  }, [apply, readOnly]);

  return { status, error, start, busy: starting || status?.phase === "downloading" || status?.phase === "refreshing" };
}
