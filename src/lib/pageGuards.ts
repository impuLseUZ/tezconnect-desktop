/**
 * The window is a web page inside: left alone, it offers "Reload" in its own right-click
 * menu and on F5 / Ctrl+R / Cmd+R. Reloading drops the video connection of a running
 * session, so none of that may be reachable.
 */
type KeyInfo = Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "metaKey" | "altKey">;

/** F5 (also with modifiers), Ctrl+R and Cmd+R, in any keyboard layout. */
export function isReloadKey(e: KeyInfo): boolean {
  if (e.key === "F5" || e.code === "F5" || e.key === "BrowserRefresh") return true;
  return (e.ctrlKey || e.metaKey) && !e.altKey && (e.code === "KeyR" || e.key.toLowerCase() === "r");
}

/** The system menu stays where it helps: text fields (Paste) and selected text (Copy). */
function keepsSystemMenu(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  if (target.closest("input, textarea, [contenteditable='true']")) return true;
  const selection = window.getSelection();
  return !!selection && !selection.isCollapsed && selection.containsNode(target, true);
}

export function installPageGuards() {
  window.addEventListener("contextmenu", (e) => {
    if (!keepsSystemMenu(e.target)) e.preventDefault();
  });
  window.addEventListener("keydown", (e) => {
    if (isReloadKey(e)) e.preventDefault();
  });
}
