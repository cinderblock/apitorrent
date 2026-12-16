import { useEffect, useRef } from "react";

import "./detailUx.css";

interface Props {
  mayWrite: boolean;
  onClose: () => void;
}

interface ShortcutRow {
  keys: string[];
  description: string;
  writeOnly?: boolean;
}

const SHORTCUTS: ShortcutRow[] = [
  { keys: ["/", "Ctrl+F"], description: "Focus torrent search (prefix with - to exclude)" },
  { keys: ["Alt+Click"], description: "Exclude a sidebar filter (status, label, group, or tracker)" },
  { keys: ["↑", "↓"], description: "Move selection (hold Shift to extend)" },
  { keys: ["Home", "End"], description: "Jump to first or last torrent" },
  { keys: ["Ctrl+A"], description: "Select all visible torrents" },
  { keys: ["Enter"], description: "Open focused torrent in a window" },
  { keys: ["Right-click", "Shift+F10"], description: "Open torrent or sidebar filter menu" },
  { keys: ["Space"], description: "Pause or resume selected torrents", writeOnly: true },
  { keys: ["E"], description: "Edit selected torrents", writeOnly: true },
  { keys: ["Del"], description: "Remove selected torrents…", writeOnly: true },
  { keys: ["Esc"], description: "Close menu, clear search, or clear selection" },
  { keys: ["?"], description: "Show or hide keyboard shortcuts" },
];

export function ShortcutsDialog({ mayWrite, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  const visible = SHORTCUTS.filter((s) => mayWrite || !s.writeOnly);

  return (
    <dialog ref={dialog} className="dialog shortcuts-dialog" onClose={onClose} aria-labelledby="shortcuts-title">
      <h2 id="shortcuts-title">Keyboard shortcuts</h2>
      <dl className="shortcuts-grid">
        {visible.map((s) => (
          <div key={s.description} style={{ display: "contents" }}>
            <dt>
              {s.keys.map((k, i) => (
                <span key={k} style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                  {i > 0 && <span className="muted">/</span>}
                  <kbd className="shortcut-kbd">{k}</kbd>
                </span>
              ))}
            </dt>
            <dd>{s.description}</dd>
          </div>
        ))}
      </dl>
      <p className="hint muted">
        Tip: Hold <kbd className="shortcut-kbd">Shift</kbd> while right-clicking anywhere to open the browser menu.
      </p>
      <div className="actions">
        <button type="button" className="primary" onClick={onClose}>
          Done
        </button>
      </div>
    </dialog>
  );
}
