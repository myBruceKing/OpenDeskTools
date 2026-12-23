import { useCallback, useEffect, useRef, useState } from "react";
import { AppShell, type AppRoute } from "../components/shell/AppShell";
import { ClipboardPage } from "../pages/clipboard/ClipboardPage";
import { CaptureQrPage } from "../pages/capture-qr/CaptureQrPage";
import { GeneralPage } from "../pages/general/GeneralPage";
import { HotkeysPage } from "../pages/hotkeys/HotkeysPage";
import { OverviewPage } from "../pages/overview/OverviewPage";
import { QuickLaunchPage } from "../pages/quick-launch/QuickLaunchPage";
import { RemoteVoicePage } from "../pages/remote-voice/RemoteVoicePage";
import { ThemePage } from "../pages/theme/ThemePage";
import { overviewClient } from "./overviewClient";
import {
  EMPTY_OVERVIEW_VIEW_MODEL,
  type OverviewLoadState,
  type OverviewViewModel
} from "./overviewModel";
import { useClipboardController } from "./useClipboardController";
import { useDesktopWebViewGuards } from "./useDesktopWebViewGuards";
import {
  createThemeRootPresentation,
  useThemeBackgroundImage,
  useDocumentTheme,
  useSystemThemePreferences
} from "./themeRuntime";
import { useThemeController } from "./useThemeController";

const routeIds: AppRoute[] = ["overview", "hotkeys", "quickLaunch", "clipboard", "captureQr", "remoteVoice", "floatingTheme", "general"];

function ClipboardRoute() {
  const clipboard = useClipboardController();
  return (
    <ClipboardPage
      state={clipboard.state}
      loadImage={clipboard.loadImage}
      loadSourceIcon={clipboard.loadSourceIcon}
      onUpdateText={clipboard.updateText}
      onSetFavorite={clipboard.setFavorite}
      onDelete={clipboard.deleteItem}
      onClearUnfavoriteHistory={clipboard.clearUnfavoriteHistory}
      onSetMonitoring={clipboard.setMonitoring}
      onUpdateSettings={clipboard.updateSettings}
    />
  );
}

function readInitialRoute(): AppRoute {
  const route = window.location.hash.replace(/^#/, "");
  return routeIds.includes(route as AppRoute) ? (route as AppRoute) : "overview";
}

function App() {
  const [overview, setOverview] = useState<OverviewViewModel>(EMPTY_OVERVIEW_VIEW_MODEL);
  const [overviewLoadState, setOverviewLoadState] = useState<OverviewLoadState>("loading");
  const [route, setRoute] = useState<AppRoute>(readInitialRoute);
  const overviewRequest = useRef<{ usageChanged: boolean } | null>(null);
  const themeController = useThemeController();
  const { systemDark, systemReducedMotion } = useSystemThemePreferences();
  const themeBackground = useThemeBackgroundImage(
    themeController.state.current?.background?.id ?? null
  );
  const themePresentation = createThemeRootPresentation(
    themeController.state.current,
    systemDark,
    systemReducedMotion,
    themeBackground.url
  );
  useDocumentTheme(themePresentation);
  useDesktopWebViewGuards();

  const refreshOverview = useCallback(async () => {
    // Navigation and explicit refreshes supersede older reads. Usage events mark this read for a follow-up.
    const request = { usageChanged: false };
    overviewRequest.current = request;
    setOverviewLoadState((current) => (current === "ready" ? current : "loading"));
    let viewModel: OverviewViewModel | null;
    do {
      request.usageChanged = false;
      try {
        viewModel = await overviewClient.load();
      } catch (error: unknown) {
        console.error("Unable to load the overview view model", error);
        viewModel = null;
      }
      if (overviewRequest.current !== request) return;
    } while (request.usageChanged);
    overviewRequest.current = null;
    setOverview(viewModel ?? EMPTY_OVERVIEW_VIEW_MODEL);
    setOverviewLoadState(viewModel ? "ready" : "error");
  }, []);

  useEffect(() => {
    void refreshOverview();

    return () => {
      overviewRequest.current = null;
    };
  }, [refreshOverview]);

  useEffect(() => {
    let active = true;
    let unsubscribe: (() => void) | null = null;

    void overviewClient
      .subscribeToUsageChanges(() => {
        if (!active) return;
        if (overviewRequest.current) {
          overviewRequest.current.usageChanged = true;
          return;
        }
        void refreshOverview();
      })
      .then((stop) => {
        if (active) {
          unsubscribe = stop;
        } else {
          stop();
        }
      })
      .catch((error: unknown) => {
        console.error("Unable to subscribe to usage statistics changes", error);
      });

    return () => {
      active = false;
      unsubscribe?.();
    };
  }, [refreshOverview]);

  const navigate = useCallback((routeId: AppRoute) => {
    if (routeId === route) {
      return;
    }
    setRoute(routeId);
    window.history.replaceState(null, "", `#${routeId}`);
    if (routeId === "overview") {
      void refreshOverview();
    }
  }, [refreshOverview, route]);

  const page = route;

  const pageContent = (() => {
    switch (page) {
      case "clipboard":
        return <ClipboardRoute />;
      case "hotkeys":
        return <HotkeysPage onSnapshotChanged={refreshOverview} />;
      case "quickLaunch":
        return <QuickLaunchPage />;
      case "captureQr":
        return <CaptureQrPage />;
      case "remoteVoice":
        return <RemoteVoicePage />;
      case "floatingTheme":
        return (
          <ThemePage
            state={themeController.state}
            backgroundImageState={themeBackground}
            onUpdate={themeController.update}
            onSelectBackground={themeController.selectBackground}
            onRemoveBackground={themeController.removeBackground}
          />
        );
      case "general":
        return <GeneralPage />;
      case "overview":
      default:
        return (
          <OverviewPage
            viewModel={overview}
            loadState={overviewLoadState}
            onRetry={refreshOverview}
          />
        );
    }
  })();

  return (
    <AppShell
      serviceState={overview.serviceState}
      activeRoute={route}
      onNavigate={navigate}
      theme={themePresentation}
      version={overview.version}
      footerVariant={page === "clipboard" ? "clipboard" : "overview"}
    >
      {pageContent}
    </AppShell>
  );
}

export default App;
