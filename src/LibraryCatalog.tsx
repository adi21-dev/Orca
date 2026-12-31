import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export type CatalogKind = "project" | "tag";
export type CatalogItem = [id: number, name: string, color: string, count: number];
export const loadCatalog = async (kind: CatalogKind) => invoke<CatalogItem[]>("list_library_catalog", {kind});

export default function LibraryCatalog({ disabled, onChanged }: { disabled: boolean; onChanged: () => void }) {
  const [open, setOpen] = useState(false);
  const [kind, setKind] = useState<CatalogKind>("project");
  const [items, setItems] = useState<CatalogItem[]>([]);
  const [id, setId] = useState<number | null>(null);
  const [target, setTarget] = useState<number | null>(null);
  const [name, setName] = useState("");
  const [color, setColor] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  useEffect(() => {
    if (!open) return;
    let active = true;
    void loadCatalog(kind).then((list) => { if (active) setItems(list); })
      .catch((error) => { if (active) setMessage(String(error)); });
    return () => { active = false; };
  }, [kind, open]);

  async function apply(action: "save" | "delete" | "merge") {
    if (disabled || busy) return;
    if (action === "delete" && !window.confirm("Delete this " + kind + " and remove it from all meetings?")) return;
    if (action === "merge" && !window.confirm("Move all assignments to the destination and delete this " + kind + "?")) return;
    setBusy(true); setMessage("");
    try {
      await invoke("update_library_catalog", {request: {kind, action, id, target, name, color}});
      setItems(await loadCatalog(kind));
      onChanged();
      if (action !== "save" || id == null) { setId(null); setTarget(null); setName(""); setColor(""); }
      setMessage("Saved.");
    } catch (error) { setMessage(String(error)); }
    finally { setBusy(false); }
  }

  return <details className="orca-organize" onToggle={(e) => setOpen(e.currentTarget.open)}>
    <summary>Manage projects and tags</summary>
    {open && <form onSubmit={(e) => { e.preventDefault(); void apply("save"); }}>
      <label>Catalog <select className="orca-input" value={kind} disabled={busy} onChange={(e) => {
        setKind(e.target.value === "tag" ? "tag" : "project");
        setItems([]); setId(null); setTarget(null); setName(""); setColor(""); setMessage("");
      }}><option value="project">Projects</option><option value="tag">Tags</option></select></label>
      <label>Item <select className="orca-input" value={id ?? ""} disabled={busy} onChange={(e) => {
        const item = items.find(([key]) => key === Number(e.target.value));
        setId(item?.[0] ?? null); setName(item?.[1] ?? ""); setColor(item?.[2] ?? ""); setTarget(null);
      }}>
        <option value="">Create new</option>
        {items.map(([key,label,,count]) => <option key={key} value={key}>{label} ({count})</option>)}
      </select></label>
      <label>Name <input className="orca-input" maxLength={kind === "project" ? 100 : 50} value={name} onChange={(e) => setName(e.target.value)} /></label>
      <label>Color <input type="color" value={color || "#64748b"} onChange={(e) => setColor(e.target.value)} /></label>
      {color && <button type="button" onClick={() => setColor("")}>Clear color</button>}
      <button type="submit" disabled={disabled || busy || !name.trim()}>Save {kind}</button>
      {id !== null && <>
        <label>Merge into <select className="orca-input" value={target ?? ""} onChange={(e) => setTarget(Number(e.target.value) || null)}>
          <option value="">Select destination</option>
          {items.filter(([key]) => key !== id).map(([key,label]) => <option key={key} value={key}>{label}</option>)}
        </select></label>
        <button type="button" disabled={disabled || busy || !target} onClick={() => void apply("merge")}>Merge {kind}</button>
        <button type="button" disabled={disabled || busy} onClick={() => void apply("delete")}>Delete {kind}</button>
      </>}
      {message && <p role="status">{message}</p>}
    </form>}
  </details>;
}
