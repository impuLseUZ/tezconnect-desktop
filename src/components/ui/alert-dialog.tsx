import * as React from "react";
import { AlertDialog as AD } from "radix-ui";
import { Button } from "./button";

/** Confirmation dialog for destructive actions. */
export function ConfirmDialog({
  trigger,
  title,
  description,
  confirmLabel,
  cancelLabel,
  onConfirm,
}: {
  trigger: React.ReactNode;
  title: string;
  description: string;
  confirmLabel: string;
  cancelLabel: string;
  onConfirm: () => void;
}) {
  return (
    <AD.Root>
      <AD.Trigger asChild>{trigger}</AD.Trigger>
      <AD.Portal>
        <AD.Overlay className="fixed inset-0 z-40 bg-[rgb(10_12_16/0.45)]" />
        <AD.Content className="animate-enter fixed inset-0 z-50 m-auto h-fit w-[min(420px,calc(100vw-32px))] rounded-lg border border-border bg-surface p-5 shadow-pop">
          <AD.Title className="text-[15px] font-semibold">{title}</AD.Title>
          <AD.Description className="mt-1.5 text-[13.5px] leading-relaxed text-muted">{description}</AD.Description>
          <div className="mt-5 flex justify-end gap-2">
            <AD.Cancel asChild>
              <Button variant="secondary">{cancelLabel}</Button>
            </AD.Cancel>
            <AD.Action asChild>
              <Button variant="danger" onClick={onConfirm}>
                {confirmLabel}
              </Button>
            </AD.Action>
          </div>
        </AD.Content>
      </AD.Portal>
    </AD.Root>
  );
}
