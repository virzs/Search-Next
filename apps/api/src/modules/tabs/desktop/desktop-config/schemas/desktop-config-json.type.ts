export type DesktopConfigWallpaperType =
  | 'image'
  | 'gradient'
  | 'application'
  | 'none';

export type DesktopConfigWallpaper = {
  type: DesktopConfigWallpaperType;
  url?: string;
  css?: string;
  id?: string;
  revision?: string;
  previewUrl?: string;
  name: string;
};

export type DesktopConfigPersonalization = {
  themeId: string;
  wallpaper: DesktopConfigWallpaper;
};

export type DesktopConfigListItem = {
  id: string | number;
  type: string;
  dataType?: string;
  position?: { row: number; col: number };
  preferredPosition?: { row: number; col: number };
  overflowOf?: string | number;
  config?: Record<string, any>;
  data?: Record<string, any>;
  children?: DesktopConfigListItem[];
};

export type DesktopConfigJson = {
  personalization?: DesktopConfigPersonalization;
  list: DesktopConfigListItem[];
};
