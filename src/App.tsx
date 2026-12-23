import { useEffect } from "react";
import { HashRouter, Route, Routes } from "react-router";
import { useTranslation } from "react-i18next";
import { Toaster } from "sonner";
import { AppIcon } from "@/components/common/Logo";
import { Button } from "@/components/ui/button";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useBootstrap } from "@/hooks/useBootstrap";
import { useApplyTheme } from "@/hooks/useTheme";
import { applyLanguage } from "@/i18n";
import { AppShell } from "@/layouts/AppShell";
import { HomePage } from "@/pages/HomePage";
import { HistoryPage } from "@/pages/HistoryPage";
import { LogsPage } from "@/pages/LogsPage";
import { PreviewPage } from "@/pages/PreviewPage";
import { SessionPage } from "@/pages/SessionPage";
import { ApprovalWindow, IncomingRequestDialog } from "@/components/session/IncomingRequestDialog";
import { SessionIndicator } from "@/components/session/SessionIndicator";
import { SettingsPage } from "@/pages/SettingsPage";
import { useSettingsStore } from "@/stores/settings";

function Splash({ error, onRetry }: { error?: string | null; onRetry?: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="grid h-full place-items-center">
      <div className="flex flex-col items-center gap-4 text-center">
        <AppIcon className={error ? "size-11" : "size-11 animate-pulse"} />
        {error ? (
          <>
            <p className="text-sm font-medium">{t("app.loadFailed")}</p>
            <p className="max-w-md text-[12px] text-muted" data-selectable>
              {error}
            </p>
            <Button variant="secondary" onClick={onRetry}>
              {t("app.retry")}
            </Button>
          </>
        ) : (
          <p className="text-[13px] text-muted">{t("app.loading")}</p>
        )}
      </div>
    </div>
  );
}

/** This webview is one of the small windows: the request or the session bar. */
const isSmallWindow = /^#\/(approval|indicator)/.test(window.location.hash);

export function App() {
  const { phase, error, retry } = useBootstrap();
  const theme = useSettingsStore((s) => s.settings?.theme);
  const language = useSettingsStore((s) => s.settings?.language);
  useApplyTheme(theme);
  useEffect(() => {
    if (language) applyLanguage(language);
  }, [language]);

  return (
    <TooltipProvider delayDuration={300}>
      {phase === "ready" ? (
        <HashRouter>
          <Routes>
            <Route element={<AppShell />}>
              <Route index element={<HomePage />} />
              <Route path="history" element={<HistoryPage />} />
              <Route path="logs" element={<LogsPage />} />
              <Route path="settings" element={<SettingsPage />} />
              <Route path="preview" element={<PreviewPage />} />
            </Route>
            {/* The remote screen uses the whole window. */}
            <Route path="session" element={<SessionPage />} />
            {/* The separate always-on-top window for an incoming request. */}
            <Route path="approval" element={<ApprovalWindow />} />
            {/* The bar on top of everything while a session opened by the password runs. */}
            <Route path="indicator" element={<SessionIndicator />} />
          </Routes>
          {!isSmallWindow && <IncomingRequestDialog />}
        </HashRouter>
      ) : (
        <Splash error={phase === "error" ? error : null} onRetry={() => void retry()} />
      )}
      <Toaster
        position="bottom-right"
        theme={theme === "system" ? "system" : theme}
        toastOptions={{ className: "!font-sans !text-[13px]" }}
      />
    </TooltipProvider>
  );
}
