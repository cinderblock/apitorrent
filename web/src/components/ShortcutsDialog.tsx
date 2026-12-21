import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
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
  { keys: ["/", t`Ctrl+F`], description: t`Focus torrent search (prefix with - to exclude)` },
  { keys: [t`Alt+Click`], description: t`Exclude a sidebar filter (status, label, group, or tracker)` },
  { keys: ["↑", "↓"], description: t`Move selection (hold Shift to extend)` },
  { keys: [t`Home`, t`End`], description: t`Jump to first or last torrent` },
  { keys: [t`Ctrl+A`], description: t`Select all visible torrents` },
  { keys: [t`Enter`], description: t`Open focused torrent in a window` },
  { keys: [t`Right-click`, t`Shift+F10`], description: t`Open torrent or sidebar filter menu` },
  { keys: [t({ message: "Space", context: "key on the keyboard" })], description: t`Pause or resume selected torrents`, writeOnly: true },
  { keys: [t`E`], description: t`Edit selected torrents`, writeOnly: true },
  { keys: [t`F2`], description: t`Rename the selected torrent`, writeOnly: true },
  { keys: [t`Del`], description: t`Remove selected torrents…`, writeOnly: true },
  { keys: [t`Esc`], description: t`Close menu, clear search, or clear selection` },
  { keys: ["?"], description: t`Show or hide keyboard shortcuts` },
];

export function ShortcutsDialog({ mayWrite, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  const visible = SHORTCUTS.filter((s) => mayWrite || !s.writeOnly);

  return (
    <dialog ref={dialog} className="dialog shortcuts-dialog" onClose={onClose} aria-labelledby="shortcuts-title">
      <h2 id="shortcuts-title"><Trans>Keyboard shortcuts</Trans></h2>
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
        <Trans>Tip: Hold <kbd className="shortcut-kbd">Shift</kbd> while right-clicking anywhere to open the browser menu.</Trans>
      </p>
      <div className="actions">
        <button type="button" className="primary" onClick={onClose}>
          <Trans>Done</Trans>
        </button>
      </div>
    </dialog>
  );
}
