// Peers' countries: on or off, and which database on the server they are looked up in.

import { t } from "@lingui/core/macro";
import { useEffect, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { PeerCountriesSettings } from "../api/generated/PeerCountriesSettings";
import type { PeerCountriesStatus } from "../api/generated/PeerCountriesStatus";
import { CountriesCredit } from "../components/countries";
import { SettingCard, SettingRow, ToggleRow } from "./controls";
import { countriesLines } from "./peerCountries";
import type { DraftProps } from "./ServerSections";

const POLL_MS = 5000;

export function PeerCountriesCard({ draft, saved, update, serverAdmin }: DraftProps) {
  const c = draft.peerCountries;
  const set = (patch: Partial<PeerCountriesSettings>) => update({ peerCountries: { ...c, ...patch } });
  return (
    <SettingCard
      title={t`Peer countries`}
      description={t`The peer list can show which country each peer is in. This server looks that up by itself, so peers' addresses aren't sent anywhere.`}
    >
      <ToggleRow
        label={t`Show peers' countries`}
        description={
          c.file.trim() === "" && (
            <>
              {t`Uses DB-IP's free database, about 4 MB. The server downloads it from download.db-ip.com, and again each month, but only while someone looks at a torrent with peers.`}{" "}
              <CountriesCredit from="dbIp" />
            </>
          )
        }
        checked={c.enabled}
        onChange={(enabled) => set({ enabled })}
      >
        <SettingRow
          label={t`Your own database`}
          description={t`The full path of an .mmdb file on the server, such as GeoLite2 Country. With one, nothing is downloaded.`}
          htmlFor="s-pc-file"
          wide
        >
          <input
            id="s-pc-file"
            type="text"
            className="s-text"
            autoComplete="off"
            spellCheck={false}
            value={c.file}
            placeholder={t`Leave empty to use DB-IP's`}
            onChange={(e) => set({ file: e.target.value })}
          />
        </SettingRow>
      </ToggleRow>
      {serverAdmin && saved.peerCountries.enabled && <CountriesState saved={saved.peerCountries} />}
    </SettingCard>
  );
}

function CountriesState({ saved }: { saved: PeerCountriesSettings }) {
  const [status, setStatus] = useState<PeerCountriesStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    const load = () =>
      void api.peerCountries().then(
        (s) => {
          if (!alive) return;
          setStatus(s);
          setError(null);
        },
        (e: unknown) => alive && setError(e instanceof Error ? e.message : String(e)),
      );
    load();
    const timer = setInterval(load, POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [saved]);
  const { text, problem } = status ? countriesLines(status) : { text: null, problem: null };
  return (
    <div className="s-row s-state">
      <div className="s-row-text" role="status">
        {(problem ?? error) && <div className="error-text">{said(problem ?? error)}</div>}
        {text && <div className="s-row-desc">{text}</div>}
      </div>
    </div>
  );
}
