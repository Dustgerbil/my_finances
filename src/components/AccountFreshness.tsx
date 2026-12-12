import { useEffect, useState } from "react";
import type { AccountFreshness as Freshness } from "../types";

function ageLabel(timestamp: number, now: number): string {
  const minutes = Math.max(0, Math.floor((now - timestamp) / 60_000));
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} ${minutes === 1 ? "minute" : "minutes"} ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} ${hours === 1 ? "hour" : "hours"} ago`;
  const days = Math.floor(hours / 24);
  return `${days} ${days === 1 ? "day" : "days"} ago`;
}

export default function AccountFreshness({ freshness, combined = false, showDownload = false }: {
  freshness: Freshness | null | undefined;
  combined?: boolean;
  showDownload?: boolean;
}) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const update = () => setNow(Date.now());
    const timer = window.setInterval(update, 60_000);
    window.addEventListener("focus", update);
    return () => { window.clearInterval(timer); window.removeEventListener("focus", update); };
  }, []);
  const source = freshness?.source_updated_at ? Date.parse(freshness.source_updated_at) : NaN;
  const known = Number.isFinite(source);
  const older = !known || now - source > 65 * 60_000;
  const downloaded = freshness?.downloaded_at ? new Date(freshness.downloaded_at).toLocaleString() : "Unknown";
  const warning = freshness?.status === "INACTIVE" ? "Connection inactive; showing saved balance."
    : freshness?.status === "BALANCE_UNAVAILABLE" ? "Provider balance unavailable; showing saved balance."
    : freshness?.status === "TIMESTAMP_UNAVAILABLE" ? "Latest source time unavailable; showing saved balance." : null;
  const label = combined ? "Oldest provider update" : "Provider updated";
  return (
    <div className={`account-freshness${older || warning ? " account-freshness-older" : ""}`}
      title={`${label}: ${known ? new Date(source).toLocaleString() : "Unknown"}. Downloaded: ${downloaded}.`}>
      <div>{known ? `${label} ${ageLabel(source, now)}` : "Provider update time unknown"}</div>
      {warning && <div>{warning}</div>}
      {showDownload && <div className="account-download-time">Downloaded: {downloaded}</div>}
    </div>
  );
}
