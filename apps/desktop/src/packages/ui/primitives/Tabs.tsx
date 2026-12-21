import * as React from "react";
import "./tabs.css";

export interface TabsProps {
  tabs: { id: string; label: string; icon?: React.ReactNode }[];
  activeTab: string;
  onChange: (id: string) => void;
  style?: React.CSSProperties;
  /** Accessible name for the tab list. */
  ariaLabel?: string;
}

/**
 * Horizontal tab strip.
 *
 * The strip is a real ARIA tablist: each trigger is a `tab` with
 * `aria-selected`, only the active tab is in the tab order, and Left/Right,
 * Home and End move between tabs (automatic activation). The matching panel is
 * the caller's; `aria-controls` is omitted rather than pointing at a panel id
 * this component does not own.
 */
export function Tabs({ tabs, activeTab, onChange, style, ariaLabel }: TabsProps) {
  const refs = React.useRef<Array<HTMLButtonElement | null>>([]);

  const move = (event: React.KeyboardEvent<HTMLButtonElement>, index: number) => {
    const last = tabs.length - 1;
    let next: number | undefined;
    if (event.key === "ArrowRight") next = index >= last ? 0 : index + 1;
    else if (event.key === "ArrowLeft") next = index <= 0 ? last : index - 1;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = last;
    if (next === undefined) return;
    event.preventDefault();
    onChange(tabs[next].id);
    refs.current[next]?.focus();
  };

  return (
    <div
      role="tablist"
      aria-label={ariaLabel}
      aria-orientation="horizontal"
      className="haru-tabs"
      style={style}
    >
      {tabs.map((tab, index) => {
        const isActive = tab.id === activeTab;
        return (
          <button
            key={tab.id}
            ref={(node) => {
              refs.current[index] = node;
            }}
            type="button"
            role="tab"
            aria-selected={isActive}
            tabIndex={isActive ? 0 : -1}
            data-active={isActive || undefined}
            className="haru-tabs-trigger"
            onClick={() => onChange(tab.id)}
            onKeyDown={(event) => move(event, index)}
          >
            {tab.icon}
            {tab.label}
          </button>
        );
      })}
    </div>
  );
}
