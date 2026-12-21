"use client";

import { useState } from "react";

function avatarSource(value?: string | null) {
  if (!value) return null;
  try {
    const url = new URL(value);
    if (url.origin !== "https://avatars.githubusercontent.com" || url.username || url.password) return null;
    return url.href;
  } catch {
    return null;
  }
}

export function GitHubAvatar({ login, url, className }: {
  login: string;
  url?: string | null;
  className: string;
}) {
  const [failed, setFailed] = useState<string | null>(null);
  const src = avatarSource(url);
  const name = login.trim().replace(/^@/, "").replace(/\[bot\]$/i, "");
  const parts = name.split(/[\s._-]+/).filter(Boolean);
  const initials = parts.length > 1 ? parts[0][0] + parts[1][0] : name.slice(0, 2);
  return (
    <span className={className} aria-hidden="true" style={{ overflow: "hidden", padding: 0 }}>
      {src && failed !== src ? (
        // The URL comes from GitHub's user object, including /in/ IDs for apps.
        // eslint-disable-next-line @next/next/no-img-element
        <img src={src} alt="" decoding="async" referrerPolicy="no-referrer"
          style={{ display: "block", width: "100%", height: "100%", objectFit: "cover", borderRadius: "inherit" }}
          onError={() => setFailed(src)} />
      ) : initials.toUpperCase() || "?"}
    </span>
  );
}
