/** @jsxRuntime automatic */
import React, { useEffect, useRef, useState } from "react";
import {
  Action, ActionPanel, Color, Icon, List, LocalStorage, Toast, environment,
  getPreferenceValues, open, showHUD, showToast,
} from "@raycast/api";
import { execFile } from "child_process";
import path from "path";

function helper(args, timeout = 12000) {
  const binary = path.join(environment.assetsPath || path.join(__dirname, "assets"), "localsend-helper");
  return new Promise((resolve, reject) => {
    execFile(binary, args, { timeout, maxBuffer: 1024 * 1024 }, (err, stdout, stderr) => {
      if (err) return reject(new Error((stderr || err.message || "Helper failed").trim()));
      try {
        resolve(JSON.parse(stdout));
      } catch {
        reject(new Error("Invalid helper response"));
      }
    });
  });
}

function deviceIcon(device) {
  if (device.deviceType === "mobile" || /iphone|android|ipad/i.test(device.deviceModel)) return Icon.Mobile;
  if (device.deviceType === "web") return Icon.Globe;
  if (["headless", "server"].includes(device.deviceType)) return Icon.Terminal;
  return Icon.Desktop;
}

export default function SendClipboard() {
  const prefs = getPreferenceValues();
  const port = String(prefs.port || "53317").trim();
  const key = "localsend.devices.v3." + port;
  const [devices, setDevices] = useState([]);
  const [clipboard, setClipboard] = useState(null);
  const [alias, setAlias] = useState("Mac");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [sending, setSending] = useState("");
  const [waiting, setWaiting] = useState(false);
  const busy = useRef(false);
  const generation = useRef(0);

  async function refresh() {
    if (busy.current) return;
    const current = ++generation.current;
    setLoading(true);
    setError("");
    setClipboard(null);
    try {
      if (!/^\d+$/.test(port) || Number(port) < 1 || Number(port) > 65535) throw new Error("Invalid LocalSend port");
      let cached = [];
      try {
        const value = JSON.parse((await LocalStorage.getItem(key)) || "[]");
        if (Array.isArray(value)) cached = value.filter(d => d && d.ip && d.alias && d.fingerprint);
      } catch { /* A missing cache can be rebuilt from discovery. */ }
      if (current !== generation.current) return;
      if (cached.length) setDevices(cached);
      const [clip, result] = await Promise.all([
        helper(["clipboard"]),
        helper(["discover", "--port", port, "--known", cached.map(d => d.ip).join(",")]),
      ]);
      if (current !== generation.current) return;
      setClipboard(clip);
      setDevices(result.devices);
      setAlias(result.selfAlias);
      try { await LocalStorage.setItem(key, JSON.stringify(result.devices)); } catch { /* Optional cache. */ }
    } catch (e) {
      if (current !== generation.current) return;
      setDevices([]);
      setError(e.message);
    } finally {
      if (current === generation.current) setLoading(false);
    }
  }

  useEffect(() => {
    refresh();
    return () => { generation.current++; };
  }, [port]);

  async function send(targets) {
    if (busy.current || loading || !clipboard) return;
    busy.current = true;
    const failures = [];
    let detail;
    try {
      for (const device of targets) {
        setSending(device.ip);
        const timer = clipboard.kind === "text" && setTimeout(() => setWaiting(true), 1200);
        try {
          const result = await helper([
            "send", "--ip", device.ip, "--port", port, "--fingerprint", device.fingerprint,
            "--alias", alias, "--revision", String(clipboard.revision),
          ], 0); // The helper limits each step itself; a total limit would cut large folders short.
          if (!result.ok) throw new Error(result.error || "Transfer failed");
          detail = result.detail;
        } catch (e) {
          failures.push(device.alias + ": " + e.message);
        } finally {
          if (timer) clearTimeout(timer);
          setWaiting(false);
        }
      }
      if (failures.length) {
        await showToast({
          style: Toast.Style.Failure,
          title: targets.length === 1 ? "Could not send clipboard" : "Sent to " + (targets.length - failures.length) + "/" + targets.length + " devices",
          message: failures.join(" · "),
        });
      } else {
        const title = targets.length === 1 ? "Sent " + detail + " to " + targets[0].alias : "Sent to all " + targets.length + " devices";
        if (prefs.closeAfterSend !== false) await showHUD(title);
        else await showToast({ style: Toast.Style.Success, title });
      }
    } finally {
      busy.current = false;
      setSending("");
    }
  }

  const refreshAction = <Action title="Refresh" icon={Icon.ArrowClockwise} shortcut={{ modifiers: ["cmd"], key: "r" }} onAction={refresh} />;
  const ready = !loading && clipboard && !["empty", "missing"].includes(clipboard.kind);
  return (
    <List isLoading={loading || (!!sending && !waiting)} searchBarPlaceholder="Send clipboard to...">
      {devices.length === 0 && !loading && (
        <List.EmptyView
          icon={error ? Icon.ExclamationMark : Icon.WifiDisabled}
          title={error ? "Could not refresh" : "No devices found"}
          description={error || "Open LocalSend with encryption enabled and press ⌘R"}
          actions={<ActionPanel>{refreshAction}</ActionPanel>}
        />
      )}
      <List.Section title="Devices" subtitle={clipboard?.summary || "Refreshing…"}>
        {devices.map(device => (
          <List.Item key={device.ip} id={device.ip} title={device.alias}
            subtitle={device.deviceModel || device.deviceType} icon={deviceIcon(device)}
            keywords={[device.ip, device.deviceModel, device.deviceType].filter(Boolean)}
            accessories={sending === device.ip
              ? [{ tag: { value: waiting ? "Awaiting confirmation" : "Sending…", color: Color.Orange } }]
              : [{ text: device.ip }]}
            actions={
              <ActionPanel>
                {ready && <Action title="Send" icon={Icon.Upload} onAction={() => send([device])} />}
                {ready && devices.length > 1 &&
                  <Action title={"Send to All (" + devices.length + ")"} icon={Icon.TwoPeople}
                    shortcut={{ modifiers: ["cmd", "shift"], key: "return" }} onAction={() => send(devices)} />}
                {refreshAction}
                <Action.CopyToClipboard title="Copy IP" content={device.ip} shortcut={{ modifiers: ["cmd"], key: "c" }} />
                <Action title="Open Debug Log" icon={Icon.Document} shortcut={{ modifiers: ["cmd"], key: "l" }}
                  onAction={async () => {
                    try { await open(path.join(process.env.HOME, ".config/localsend-tinycast/debug.log")); }
                    catch { await showToast({ style: Toast.Style.Failure, title: "No log available yet" }); }
                  }} />
              </ActionPanel>
            } />
        ))}
      </List.Section>
    </List>
  );
}
