// Which network interfaces a space's torrents use: the server's, or a list of its own.

import { t } from "@lingui/core/macro";
import { useRef } from "react";

import { said } from "../i18n/said";
import type { NetworkOverview } from "../api/generated/NetworkOverview";
import type { NetworkSettings } from "../api/generated/NetworkSettings";
import type { NetworkStatus } from "../api/generated/NetworkStatus";
import { ChoiceCards, type Choice } from "../settings/controls";
import { NetworkFields, useNetworkOverview } from "../settings/NetworkCard";
import "../settings/settings.css";

type Whose = "server" | "own";

export function SpaceNetworks(props: { slug: string | null; value: NetworkSettings | null; onChange: (own: NetworkSettings | null) => void }) {
  const { overview, error } = useNetworkOverview(true);
  return <SpaceNetworksView {...props} overview={overview} error={error} />;
}

export function SpaceNetworksView({
  slug,
  value,
  onChange,
  overview,
  error = null,
}: {
  /** Null for a space that isn't created yet. */
  slug: string | null;
  /** The space's own; null: the server's. */
  value: NetworkSettings | null;
  onChange: (own: NetworkSettings | null) => void;
  overview: NetworkOverview | null;
  error?: string | null;
}) {
  // What it was before "the server's" was picked, to come back to.
  const before = useRef<NetworkSettings>({ interfaces: [], privateOnAll: false });
  const name = (n: NetworkStatus) => (n.backup ? t`${{ name: n.interface }} (backup)` : n.interface);
  const servers = overview?.server.map(name).join(", ") || t`Any interface`;
  const options: Choice<Whose>[] = [
    { value: "server", label: t`Same as the server`, description: overview ? servers : undefined },
    { value: "own", label: t`Its own list`, description: t`Choose the interfaces for this space's torrents here.` },
  ];
  return (
    <div className="space-networks">
      <ChoiceCards
        label={t`Network interfaces of this space's torrents`}
        columns={2}
        value={value ? "own" : "server"}
        options={options}
        onChange={(whose) => {
          if (whose === "own") return onChange(value ?? before.current);
          if (value) before.current = value;
          onChange(null);
        }}
      />
      {value && (
        <NetworkFields
          value={value}
          onChange={onChange}
          interfaces={overview?.interfaces ?? []}
          statuses={overview?.spaces.find((s) => s.space === slug)?.networks ?? []}
        />
      )}
      {error && <p className="error-text">{said(error)}</p>}
    </div>
  );
}
