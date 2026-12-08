import { convertLegacyDesktopPages, getDesktopNextItemSize } from "zs_library";
import type { PositionedItem } from "zs_library";
import type {
  DesktopItemData,
  DesktopPage,
  DesktopSortItem,
  DesktopTypeConfigMap,
} from "./types";

type PlacedItem = PositionedItem<DesktopItemData>;

function hasPosition(item: DesktopSortItem): item is PlacedItem {
  const pos = item.position;
  return (
    !!pos &&
    Number.isSafeInteger(pos.col) &&
    pos.col >= 0 &&
    Number.isSafeInteger(pos.row) &&
    pos.row >= 0
  );
}

function placeItem(
  items: PlacedItem[],
  item: DesktopSortItem,
  columns: number,
  sizes: DesktopTypeConfigMap,
): PlacedItem {
  const span = (entry: DesktopSortItem) =>
    getDesktopNextItemSize(entry.type, entry.config?.sizeId, sizes);
  const occupied = items.map((entry) => ({
    ...entry.position,
    size: span(entry),
  }));
  const size = span(item);
  const width = Math.min(size.col, columns);
  const nextRow = occupied.reduce(
    (end, cell) => Math.max(end, cell.row + cell.size.row),
    0,
  );
  for (let row = 0; row < nextRow; row++) {
    for (let col = 0; col + width <= columns; col++) {
      if (
        occupied.every(
          (cell) =>
            col + width <= cell.col ||
            col >= cell.col + cell.size.col ||
            row + size.row <= cell.row ||
            row >= cell.row + cell.size.row,
        )
      ) {
        return { ...item, position: { row, col } };
      }
    }
  }
  return { ...item, position: { row: nextRow, col: 0 } };
}

export function restoreDesktopItems(
  children: DesktopSortItem[],
  columns: number,
  typeConfigMap: DesktopTypeConfigMap,
): PlacedItem[] {
  if (children.every(hasPosition)) return children;
  const placed = children.filter(hasPosition);
  if (!placed.length) {
    return convertLegacyDesktopPages([{ id: 0, children }], {
      columns,
      typeConfigMap,
    })[0].children;
  }
  return children.map((item) => {
    if (hasPosition(item)) return item;
    const added = placeItem(placed, item, columns, typeConfigMap);
    placed.push(added);
    return added;
  });
}

export function appendDesktopItem(
  page: DesktopPage,
  item: DesktopSortItem,
  columns: number,
  sizes: DesktopTypeConfigMap,
): DesktopPage {
  // 在自动页上手动添加图标时，与 DesktopNext 的手动放置行为一致。
  const { overflowOf, ...manualPage } = page;
  const children =
    overflowOf === undefined
      ? page.children
      : page.children.map(
          ({ preferredPosition: _originalPosition, ...child }) => child,
        );
  return {
    ...manualPage,
    children: [...children, placeItem(children, item, columns, sizes)],
  };
}

// 尺寸变化只会改变显示位置和自动页，仍应允许未编辑过的桌面接收新的默认配置。
export function isDesktopReflow(previous: DesktopPage[], next: DesktopPage[]) {
  const manualIds = (pages: DesktopPage[]) =>
    pages.filter((p) => p.overflowOf === undefined).map((p) => p.id);
  const before = manualIds(previous);
  const after = manualIds(next);
  if (before.length !== after.length || before.some((id, i) => id !== after[i]))
    return false;

  const original = new Map<
    DesktopSortItem["id"],
    { owner: DesktopPage["id"]; item: PlacedItem }
  >();
  for (const page of previous) {
    for (const item of page.children)
      original.set(item.id, { owner: page.overflowOf ?? page.id, item });
  }
  for (const page of next) {
    for (const item of page.children) {
      const entry = original.get(item.id);
      if (!entry || entry.owner !== (page.overflowOf ?? page.id)) return false;
      const old = entry.item;
      const oldPosition = old.preferredPosition ?? old.position;
      const newPosition = item.preferredPosition ?? item.position;
      if (
        oldPosition.col !== newPosition.col ||
        oldPosition.row !== newPosition.row ||
        old.config !== item.config ||
        old.data !== item.data ||
        old.children !== item.children ||
        old.type !== item.type ||
        old.dataType !== item.dataType
      )
        return false;
      original.delete(item.id);
    }
  }
  return original.size === 0;
}
