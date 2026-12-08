import DefaultDTOValidationPipe from "src/public/pipe/dtoValid";
import { DesktopConfigJsonDto } from "./desktop-config.dto";

const pipe = new DefaultDTOValidationPipe();
const validate = (list: unknown[]) =>
  pipe.transform({ list }, { type: "body", metatype: DesktopConfigJsonDto });

describe("桌面配置的网格坐标", () => {
  it("保留自动页、图标位置和重排前的位置，兼容文件夹及旧桌面", async () => {
    const list = [
      {
        id: 0,
        type: "page",
        data: { name: "首页" },
        children: [{ id: "old", type: "app" }],
      },
      {
        id: "overflow",
        type: "page",
        overflowOf: 0,
        children: [
          {
            id: "folder",
            type: "group",
            position: { row: 0, col: 0 },
            preferredPosition: { row: 2, col: 6 },
            children: [{ id: "child", type: "app" }],
          },
        ],
      },
    ];
    await expect(validate(list)).resolves.toMatchObject({ list });
  });

  it.each([null, { row: -1, col: 0 }, { row: 0.5, col: 1 }, { col: 0 }])(
    "拒绝无效坐标 %j",
    async (position) => {
      await expect(
        validate([
          {
            id: "home",
            type: "page",
            children: [{ id: "app", type: "app", position }],
          },
        ]),
      ).rejects.toThrow("Validation failed");
    },
  );
});
