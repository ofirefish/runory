import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

type TooltipSide = "right" | "left" | "top" | "bottom";

type TooltipPosition = {
  top: number;
  left: number;
};

export function Tooltip({
  content,
  children,
  side = "right",
  sideOffset = 10,
  delayMs = 80,
  disabled = false,
}: {
  content: ReactNode;
  children: ReactNode;
  side?: TooltipSide;
  sideOffset?: number;
  delayMs?: number;
  disabled?: boolean;
}) {
  const id = useId();
  const anchorRef = useRef<HTMLSpanElement | null>(null);
  const timerRef = useRef<number | null>(null);
  const [visible, setVisible] = useState(false);
  const [position, setPosition] = useState<TooltipPosition | null>(null);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const hide = useCallback(() => {
    clearTimer();
    setVisible(false);
  }, [clearTimer]);

  const measure = useCallback(() => {
    const element = anchorRef.current;
    if (!element) return null;
    const rect = element.getBoundingClientRect();
    if (side === "right") return { top: rect.top + rect.height / 2, left: rect.right + sideOffset };
    if (side === "left") return { top: rect.top + rect.height / 2, left: rect.left - sideOffset };
    if (side === "top") return { top: rect.top - sideOffset, left: rect.left + rect.width / 2 };
    return { top: rect.bottom + sideOffset, left: rect.left + rect.width / 2 };
  }, [side, sideOffset]);

  const show = useCallback(() => {
    if (disabled || !content) return;
    clearTimer();
    const openNow = () => {
      const next = measure();
      if (!next) return;
      setPosition(next);
      setVisible(true);
    };
    if (delayMs <= 0) {
      openNow();
    } else {
      timerRef.current = window.setTimeout(openNow, delayMs);
    }
  }, [clearTimer, content, delayMs, disabled, measure]);

  useEffect(() => {
    if (disabled) hide();
  }, [disabled, hide]);

  useEffect(() => {
    if (!visible) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") hide();
    };
    const onViewportChange = () => {
      const next = measure();
      if (next) setPosition(next);
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", onViewportChange);
    window.addEventListener("scroll", onViewportChange, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", onViewportChange);
      window.removeEventListener("scroll", onViewportChange, true);
    };
  }, [hide, measure, visible]);

  useEffect(() => clearTimer, [clearTimer]);

  return (
    <span
      ref={anchorRef}
      className="tooltip-anchor"
      aria-describedby={visible ? id : undefined}
      onMouseEnter={show}
      onMouseLeave={hide}
      onFocus={show}
      onBlur={hide}
      onPointerDown={hide}
    >
      {children}
      {visible && position && createPortal(
        <div
          id={id}
          role="tooltip"
          className="ui-tooltip"
          data-side={side}
          style={{ top: `${position.top}px`, left: `${position.left}px` }}
        >
          <span className="ui-tooltip-arrow" aria-hidden="true" />
          <span className="ui-tooltip-label">{content}</span>
        </div>,
        document.body,
      )}
    </span>
  );
}
