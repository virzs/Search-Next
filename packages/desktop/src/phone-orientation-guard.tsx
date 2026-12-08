import { useLayoutEffect, useRef, type ReactNode } from "react";
import { useDesktopViewportMode } from "./grid";
import "./phone-orientation-guard.css";

export function PhoneOrientationGuard({
  children,
  message,
}: {
  children: ReactNode;
  message: string;
}) {
  const blocked = useDesktopViewportMode() === "phone-landscape";
  const dialogRef = useRef<HTMLDialogElement>(null);

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (!blocked || !dialog) return;
    // 原生模态框也会阻止用户操作挂载在 body 下的弹窗。
    dialog.showModal();
    return () => dialog.close();
  }, [blocked]);

  return (
    <>
      <div style={{ display: blocked ? "none" : "contents" }}>{children}</div>
      <dialog
        ref={dialogRef}
        className="sn-phone-orientation"
        aria-label={message}
        onCancel={(event) => event.preventDefault()}
        onKeyDown={(event) => event.stopPropagation()}
      >
        <p>{message}</p>
      </dialog>
    </>
  );
}
