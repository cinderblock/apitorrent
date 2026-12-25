import type { SVGProps } from "react";

type IconProps = SVGProps<SVGSVGElement> & { size?: number };

function Icon({ size = 16, children, ...props }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...props}
    >
      {children}
    </svg>
  );
}

export function IconPlus(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 3.25v9.5M3.25 8h9.5" />
    </Icon>
  );
}

export function IconPlay(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.5 3.25 12.25 8 4.5 12.75z" fill="currentColor" stroke="none" />
    </Icon>
  );
}

/** Two play arrows: started past the queue. */
export function IconForceStart(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.5 3.5 8 8l-5.5 4.5zM8.25 3.5 13.75 8l-5.5 4.5z" fill="currentColor" stroke="none" />
    </Icon>
  );
}

export function IconPause(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="4" y="3.25" width="2.75" height="9.5" rx="0.75" fill="currentColor" stroke="none" />
      <rect x="9.25" y="3.25" width="2.75" height="9.5" rx="0.75" fill="currentColor" stroke="none" />
    </Icon>
  );
}

export function IconTrash(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.75 4.25h10.5M6 4.25V3a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.25M4.5 4.25l.5 8.5a1 1 0 0 0 1 .95h4a1 1 0 0 0 1-.95l.5-8.5" />
    </Icon>
  );
}

export function IconEdit(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M11.2 2.5a1.5 1.5 0 0 1 2.12 2.12L6.2 11.75 3 12.75l1-3.2 7.2-7.05Z" />
    </Icon>
  );
}

export function IconRefresh(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M13 8a5 5 0 1 1-1.35-3.42" />
      <path d="M13 2.75v2.75h-2.75" />
    </Icon>
  );
}

export function IconQueueTop(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3.5 3.25h9M8 13V5.75M4.75 8.75 8 5.5l3.25 3.25" />
    </Icon>
  );
}

export function IconQueueUp(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 12.75V3.5M4.5 7 8 3.5 11.5 7" />
    </Icon>
  );
}

export function IconQueueDown(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 3.25v9.25M4.5 9 8 12.5 11.5 9" />
    </Icon>
  );
}

export function IconQueueBottom(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3.5 12.75h9M8 3v7.25M4.75 7.25 8 10.5l3.25-3.25" />
    </Icon>
  );
}

export function IconSettings(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="8" r="2.25" />
      <path d="M8 1.75v1.5M8 12.75v1.5M1.75 8h1.5M12.75 8h1.5M3.58 3.58l1.06 1.06M11.36 11.36l1.06 1.06M12.42 3.58l-1.06 1.06M4.64 11.36l-1.06 1.06" />
    </Icon>
  );
}

export function IconRules(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.5 4.25h11M2.5 8h7M2.5 11.75h4.5" />
      <path d="m10.75 9.75 1.5 1.5 2.5-3" />
    </Icon>
  );
}

export function IconPlugins(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M6.25 2.75h3.5v2h2a1.5 1.5 0 0 1 1.5 1.5v2h-2a1.25 1.25 0 0 0 0 2.5h2v2a1.5 1.5 0 0 1-1.5 1.5h-7.5a1.5 1.5 0 0 1-1.5-1.5v-6.5a1.5 1.5 0 0 1 1.5-1.5h2v-2Z" />
    </Icon>
  );
}

export function IconServer(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.25" y="2.5" width="11.5" height="4.25" rx="1" />
      <rect x="2.25" y="9.25" width="11.5" height="4.25" rx="1" />
      <circle cx="4.75" cy="4.625" r="0.65" fill="currentColor" stroke="none" />
      <circle cx="4.75" cy="11.375" r="0.65" fill="currentColor" stroke="none" />
    </Icon>
  );
}

export function IconGlobe(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="8" r="5.75" />
      <path d="M2.25 8h11.5M8 2.25c3.6 3.4 3.6 8.1 0 11.5M8 2.25c-3.6 3.4-3.6 8.1 0 11.5" />
    </Icon>
  );
}

/** A proxy: something on the way. */
export function IconProxy(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="8" r="2.75" />
      <path d="M1.75 8h3.5M10.75 8h3.5" />
    </Icon>
  );
}

/** A network interface: a socket for a cable. */
export function IconNetwork(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.75 3h10.5v7.5h-2.5V13h-5.5v-2.5h-2.5Z" />
      <path d="M5.75 3v2.25M8 3v2.25M10.25 3v2.25" />
    </Icon>
  );
}

export function IconComputer(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.25" y="2.75" width="11.5" height="7.75" rx="1.25" />
      <path d="M5.25 13.25h5.5M8 10.5v2.75" />
    </Icon>
  );
}

export function IconUser(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="5.25" r="2.5" />
      <path d="M3 13.5c.6-2.5 2.5-3.75 5-3.75s4.4 1.25 5 3.75" />
    </Icon>
  );
}

export function IconSun(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="8" r="2.5" />
      <path d="M8 1.75v1.5M8 12.75v1.5M1.75 8h1.5M12.75 8h1.5M3.58 3.58l1.06 1.06M11.36 11.36l1.06 1.06M12.42 3.58l-1.06 1.06M4.64 11.36l-1.06 1.06" />
    </Icon>
  );
}

export function IconMoon(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M12.75 9.85A5.25 5.25 0 0 1 6.15 3.25a5.5 5.5 0 1 0 6.6 6.6Z" />
    </Icon>
  );
}

export function IconSystem(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="8" r="5.5" />
      <path d="M8 2.5a5.5 5.5 0 0 1 0 11Z" fill="currentColor" stroke="none" />
    </Icon>
  );
}

export function IconUpdate(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 12.25V3.75M4.75 7 8 3.75 11.25 7M3.25 13.25h9.5" />
    </Icon>
  );
}

export function IconMenu(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.5 4.25h11M2.5 8h11M2.5 11.75h11" />
    </Icon>
  );
}

export function IconMore(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="3.5" cy="8" r="1.15" fill="currentColor" stroke="none" />
      <circle cx="8" cy="8" r="1.15" fill="currentColor" stroke="none" />
      <circle cx="12.5" cy="8" r="1.15" fill="currentColor" stroke="none" />
    </Icon>
  );
}

export function IconSearch(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="7" cy="7" r="4.25" />
      <path d="m10.25 10.25 3 3" />
    </Icon>
  );
}

export function IconChevronDown(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.25 6.25 8 10l3.75-3.75" />
    </Icon>
  );
}

export function IconCheck(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M3.25 8.5 6.5 11.75 12.75 4.75" />
    </Icon>
  );
}

/** Points the way one reads. */
export function IconChevronRight(props: IconProps) {
  return (
    <Icon className="mirrored" {...props}>
      <path d="M6.25 4.25 10 8l-3.75 3.75" />
    </Icon>
  );
}

export function IconCopy(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="5.5" y="5.5" width="7.75" height="7.75" rx="1.25" />
      <path d="M10.5 5.5V4a1.25 1.25 0 0 0-1.25-1.25H4A1.25 1.25 0 0 0 2.75 4v5.25A1.25 1.25 0 0 0 4 10.5h1.5" />
    </Icon>
  );
}

export function IconFolder(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.25 4.5a1.25 1.25 0 0 1 1.25-1.25h3l1.35 1.5h4.65a1.25 1.25 0 0 1 1.25 1.25v5.5a1.25 1.25 0 0 1-1.25 1.25h-9a1.25 1.25 0 0 1-1.25-1.25z" />
    </Icon>
  );
}

/** Out of here, the way one reads. */
export function IconExternal(props: IconProps) {
  return (
    <Icon className="mirrored" {...props}>
      <path d="M9.5 2.75h3.75V6.5M13.25 2.75 7.5 8.5" />
      <path d="M12.25 9.25v2.5a1.5 1.5 0 0 1-1.5 1.5h-6.5a1.5 1.5 0 0 1-1.5-1.5v-6.5a1.5 1.5 0 0 1 1.5-1.5h2.5" />
    </Icon>
  );
}

export function IconTag(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.75 8.25V3.75a1 1 0 0 1 1-1h4.5l5 5a1.25 1.25 0 0 1 0 1.77l-3.73 3.73a1.25 1.25 0 0 1-1.77 0z" />
      <circle cx="5.75" cy="5.75" r="0.85" fill="currentColor" stroke="none" />
    </Icon>
  );
}

export function IconBookmark(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.25 2.75h7.5v10.5L8 10.5l-3.75 2.75z" />
    </Icon>
  );
}

export function IconFilter(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.5 3.5h11l-4.25 5v4l-2.5-1.25V8.5z" />
    </Icon>
  );
}

/** Several things in one box. */
export function IconPack(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.5 5.25 8 2.5l5.5 2.75v5.5L8 13.5l-5.5-2.75z" />
      <path d="M2.5 5.25 8 8l5.5-2.75M8 8v5.5" />
    </Icon>
  );
}

export function IconFiles(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 2.5h5.25L12.5 5.75v7.75H4z" />
      <path d="M9.25 2.5v3.25h3.25" />
    </Icon>
  );
}

export function IconPeers(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="5.75" cy="5.5" r="2" />
      <path d="M2.25 12.75c.45-2 1.8-3 3.5-3s3.05 1 3.5 3" />
      <circle cx="11" cy="6" r="1.65" />
      <path d="M10.75 9.85c1.3.2 2.4 1.05 2.9 2.9" />
    </Icon>
  );
}

export function IconTracker(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="8" r="1.4" fill="currentColor" stroke="none" />
      <path d="M5.25 5.25a3.9 3.9 0 0 0 0 5.5M10.75 5.25a3.9 3.9 0 0 1 0 5.5" />
      <path d="M3.15 3.15a6.85 6.85 0 0 0 0 9.7M12.85 3.15a6.85 6.85 0 0 1 0 9.7" />
    </Icon>
  );
}

export function IconBan(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="8" r="5.5" />
      <path d="m4.2 4.2 7.6 7.6" />
    </Icon>
  );
}

export function IconQueue(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.75 4.25h6.5M2.75 8h6.5M2.75 11.75h4.5M12 5.25v6.5M10 9.75 12 11.75 14 9.75" />
    </Icon>
  );
}

export function IconX(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="m4.25 4.25 7.5 7.5M11.75 4.25l-7.5 7.5" />
    </Icon>
  );
}

export function IconKeyboard(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2" y="3.75" width="12" height="8.5" rx="1.5" />
      <path d="M4.5 6.5h1M7.5 6.5h1M10.5 6.5h1M5.25 9.5h5.5" />
    </Icon>
  );
}

export function IconColumns(props: IconProps) {
  return (
    <Icon {...props}>
      <rect x="2.25" y="3" width="11.5" height="10" rx="1.25" />
      <path d="M6.25 3v10M10 3v10" />
    </Icon>
  );
}

export function IconSortAsc(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.5 12V4M2.5 6 4.5 4 6.5 6M9 5h4.5M9 8h3.5M9 11h2.5" />
    </Icon>
  );
}

export function IconSortDesc(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4.5 4v8M2.5 10 4.5 12 6.5 10M9 5h4.5M9 8h3.5M9 11h2.5" />
    </Icon>
  );
}

export function IconEyeOff(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.25 2.25 13.75 13.75" />
      <path d="M6.4 3.7A6.5 6.5 0 0 1 8 3.5c3.25 0 5.5 2.5 6.25 4.5a9.3 9.3 0 0 1-1.9 2.75" />
      <path d="M9.6 12.3A6.5 6.5 0 0 1 8 12.5c-3.25 0-5.5-2.5-6.25-4.5a9.3 9.3 0 0 1 2.25-3.1" />
    </Icon>
  );
}

export function IconMagnet(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M4 3v5a4 4 0 0 0 8 0V3" />
      <path d="M4 5.75h2.5V3H4zM9.5 5.75H12V3H9.5z" />
    </Icon>
  );
}

export function IconLink(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M6.75 9.25a2.5 2.5 0 0 0 3.54 0l2.46-2.46a2.5 2.5 0 0 0-3.54-3.54l-.96.96" />
      <path d="M9.25 6.75a2.5 2.5 0 0 0-3.54 0L3.25 9.21a2.5 2.5 0 0 0 3.54 3.54l.96-.96" />
    </Icon>
  );
}

export function IconDownload(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 2.75v7.5M5 7.5 8 10.5l3-3M3 13h10" />
    </Icon>
  );
}

export function IconClock(props: IconProps) {
  return (
    <Icon {...props}>
      <circle cx="8" cy="8" r="5.5" />
      <path d="M8 4.75V8l2.25 1.5" />
    </Icon>
  );
}

export function IconActivity(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2 9.5h2.25L6 4.75l2.5 6.5 2-3.75L12 9.5h2" />
    </Icon>
  );
}

export function IconSliders(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M2.5 4.5h3.5M9.5 4.5h4M2.5 8h7M12.5 8h1M2.5 11.5h2M7.5 11.5h6" />
      <circle cx="7.75" cy="4.5" r="1.5" />
      <circle cx="11" cy="8" r="1.5" />
      <circle cx="6" cy="11.5" r="1.5" />
    </Icon>
  );
}

export function IconHeight(props: IconProps) {
  return (
    <Icon {...props}>
      <path d="M8 2.75v10.5M5.5 5.25 8 2.75l2.5 2.5M5.5 10.75 8 13.25l2.5-2.5" />
    </Icon>
  );
}
