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
