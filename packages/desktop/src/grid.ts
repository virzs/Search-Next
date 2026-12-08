import { useMemo, useSyncExternalStore } from "react";
import type { DesktopGridConfig } from "zs_library";

export const gridSizes = {
  "4x5": { columns: 4, rows: 5 },
  "4x6": { columns: 4, rows: 6 },
  "5x6": { columns: 5, rows: 6 },
  "6x4": { columns: 6, rows: 4 },
  "8x5": { columns: 8, rows: 5 },
  "10x6": { columns: 10, rows: 6 },
} as const;

export type GridPreset = "auto" | keyof typeof gridSizes;
export type GridDevice = "desktop" | "tablet" | "mobile";
export type GridPreferences = Partial<Record<GridDevice, GridPreset>>;

const largeScreenPresets = ["6x4", "8x5", "10x6"] as const;
export const gridPresets: Record<GridDevice, readonly GridPreset[]> = {
  desktop: ["auto", ...largeScreenPresets],
  tablet: largeScreenPresets,
  mobile: ["4x5", "4x6", "5x6"],
};

const phoneShortSide = 600;
const phoneLandscapeMaxWidth = 960;
const desktopMinWidth = 1200;
type ViewportMode = GridDevice | "phone-landscape";

export function parseGridPreferences(value: unknown): GridPreferences {
  if (!value || typeof value !== "object") return {};
  const result: GridPreferences = {};
  for (const device of ["desktop", "tablet", "mobile"] as const) {
    const preset = gridPresets[device].find(
      (id) => id === (value as GridPreferences)[device],
    );
    if (preset) result[device] = preset;
  }
  return result;
}

function currentMode(): ViewportMode {
  const { innerWidth: width, innerHeight: height } = window;
  const landscape = width > height;
  if (width < phoneShortSide || (height < phoneShortSide && width < phoneLandscapeMaxWidth)) {
    return landscape ? "phone-landscape" : "mobile";
  }

  // 宽屏平板横置时可能超过电脑断点，结合宽高比保留平板布局。
  const wideTablet = width <= 1366 && width / height <= 1.5;
  return width < desktopMinWidth || wideTablet ? "tablet" : "desktop";
}

function subscribeViewport(listener: () => void) {
  window.addEventListener("resize", listener);
  return () => window.removeEventListener("resize", listener);
}

export function useDesktopViewportMode() {
  return useSyncExternalStore(
    subscribeViewport,
    currentMode,
    () => "desktop" as const,
  );
}

const defaultPresets: Record<GridDevice, GridPreset> = {
  desktop: "auto",
  tablet: "6x4",
  mobile: "4x5",
};

export function useDesktopGrid(
  preferences: GridPreferences = {},
  previewDevice?: GridDevice,
) {
  const mode = useDesktopViewportMode();
  const device = previewDevice ?? (mode === "phone-landscape" ? "mobile" : mode);
  const saved = preferences[device];
  const preset =
    saved && gridPresets[device].includes(saved)
      ? saved
      : defaultPresets[device];
  const grid = useMemo<DesktopGridConfig>(() => {
    if (preset === "auto") return {};
    const size = gridSizes[preset];
    return { ...size, mobile: size };
  }, [preset]);
  return { grid, device, preset };
}

export function getDesktopColumns(
  canvasWidth: number,
  grid: DesktopGridConfig,
) {
  if (typeof grid.columns === "number") return grid.columns;
  // 旧版没有保存列数，沿用桌面容器的内边距和 64px 图标对应的 112px 格宽。
  const padding = Math.min(34, Math.max(16, window.innerWidth * 0.05));
  return Math.max(1, Math.floor((canvasWidth - 2 * padding) / 112));
}
