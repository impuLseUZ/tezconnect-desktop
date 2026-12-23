import { useTranslation } from "react-i18next";
import { DropdownMenu } from "radix-ui";
import { Keyboard } from "lucide-react";
import { Button } from "@/components/ui/button";
import { shortcutsFor, type Shortcut } from "@/lib/remoteInput";

/** Toolbar menu that presses system shortcuts on the remote computer. */
export function KeysMenu({
  macHost,
  onSend,
  onClosed,
}: {
  macHost: boolean;
  onSend: (shortcut: Shortcut) => void;
  /** The menu closed: the keyboard goes back to the remote picture. */
  onClosed: () => void;
}) {
  const { t } = useTranslation();
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger asChild>
        <Button
          variant="ghost"
          size="icon"
          aria-label={t("session.viewer.keys")}
          title={t("session.viewer.keys")}
          className="text-white/70 hover:bg-white/10 hover:text-white active:bg-white/15 data-[state=open]:bg-white/12 data-[state=open]:text-white"
        >
          <Keyboard />
        </Button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          align="end"
          sideOffset={6}
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            onClosed();
          }}
          className="animate-enter z-50 min-w-52 rounded-lg border border-white/10 bg-[#16171c]/95 p-1 text-[13px] text-white/85 shadow-xl"
        >
          <DropdownMenu.Label className="px-2.5 pt-1 pb-1.5 text-[12px] text-white/50">{t("session.viewer.keysPress")}</DropdownMenu.Label>
          {shortcutsFor(macHost).map((s) => (
            <DropdownMenu.Item
              key={s.label}
              onSelect={() => onSend(s)}
              className="cursor-pointer rounded-md px-2.5 py-1.5 outline-none select-none data-highlighted:bg-white/12 data-highlighted:text-white"
            >
              {s.label}
            </DropdownMenu.Item>
          ))}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}
