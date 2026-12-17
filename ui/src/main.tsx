import "./styles.css";
import { Bird } from "lucide-react";
import { StrictMode, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { createBrowserRouter, Navigate, RouterProvider, useRouteError } from "react-router";
import { Layout } from "./components/Layout";
import { Button } from "./components/ui";
import { core } from "./core";
import { isApp, savedServer, serverOrigin } from "./lib/desktop";
import "./lib/desktopNotifications";
import "./lib/notifications";
import { getState, setState, useStore } from "./lib/store";
import { DevicePage } from "./pages/DevicePage";
import { Devices } from "./pages/Fleet";
import { Inbox } from "./pages/Inbox";
import { Workspaces } from "./pages/Workspaces";
import { ConnectServer } from "./pages/ConnectServer";
import { Onboarding } from "./pages/Onboarding";
import { Settings } from "./pages/Settings";
import { NewTask, TaskList, TaskView } from "./pages/Tasks";

// Development only: lets tests inspect state and call the core directly.
if (import.meta.env.DEV) Object.assign(window, { __volery: { core, getState } });

/** Shown instead of the router's developer screen when a page throws. */
function PageError() {
  const error = useRouteError();
  return (
    <div className="grid min-h-dvh place-items-center p-6">
      <div className="max-w-md text-center">
        <h1 className="text-[18px] font-semibold">Something went wrong</h1>
        <p className="mt-2 text-[14.5px] leading-relaxed text-muted">This page couldn’t be shown. Your chats and devices are fine.</p>
        <p className="mt-3 break-words font-mono text-[12.5px] text-muted">{error instanceof Error ? error.message : String(error)}</p>
        <div className="mt-6 flex justify-center gap-2">
          <Button onClick={() => window.location.assign("/")}>Go to Inbox</Button>
          <Button variant="primary" onClick={() => window.location.reload()}>
            Reload
          </Button>
        </div>
      </div>
    </div>
  );
}

const router = createBrowserRouter([
  {
    element: <Layout />,
    errorElement: <PageError />,
    children: [
      { path: "/", element: <Inbox /> },
      { path: "/devices", element: <Devices /> },
      { path: "/workspaces", element: <Workspaces /> },
      { path: "/device/:id", element: <DevicePage /> },
      { path: "/device/:id/s/:sid", element: <DevicePage /> },
      { path: "/device/:id/:tab", element: <DevicePage /> },
      // Approvals live in the Inbox; old links land there.
      { path: "/approvals", element: <Navigate to="/" replace /> },
      { path: "/tasks", element: <TaskList /> },
      { path: "/tasks/new", element: <NewTask /> },
      { path: "/tasks/:sid", element: <TaskView /> },
      { path: "/settings", element: <Settings /> },
      { path: "*", element: <Inbox /> },
    ],
  },
]);

function Toasts() {
  const toasts = useStore((s) => s.toasts);
  return (
    <div
      className="pointer-events-none fixed bottom-5 right-5 z-50 flex w-[380px] flex-col gap-2 phone:inset-x-3 phone:bottom-auto phone:top-[calc(env(safe-area-inset-top)+0.5rem)] phone:w-auto"
      aria-live="polite"
    >
      {toasts.map((t) => (
        <div
          key={t.id}
          className={`pointer-events-auto rounded-xl border px-4 py-3 text-[14px] leading-relaxed shadow-card ${t.tone === "error" ? "border-danger/40 bg-surface text-danger" : "border-border bg-surface text-fg"}`}
        >
          {t.text}
        </div>
      ))}
    </div>
  );
}

function App() {
  const phase = useStore((s) => s.phase);
  const removed = useStore((s) => s.removed);

  useEffect(() => {
    if (!savedServer()) return;
    core.start(serverOrigin()).then(
      (r) => (r.phase === "member" ? setState({ phase: "member", me: r }) : setState({ phase: "setup", setup: r })),
      (e) => setState({ phase: "setup", setup: { error: String(e) } }),
    );
  }, []);

  // Removal shown by the account's signed membership list (not just the server's word):
  // forget the keys and saved history at once, not when someone presses Start over.
  const removedBySignedList = useStore((s) => s.roster?.endpoints.some((x) => x.isMe && x.revoked) ?? false);
  useEffect(() => {
    if (removed && removedBySignedList) void core.forgetBrowser().catch(() => {});
  }, [removed, removedBySignedList]);

  if (!savedServer()) return <ConnectServer />;
  if (removed) {
    return (
      <div className="grid min-h-dvh place-items-center px-6 text-center">
        <div className="max-w-md">
          <h1 className="text-[22px] font-semibold">{isApp ? "This app was removed" : "This browser was removed"}</h1>
          <p className="mt-2 text-[15px] leading-relaxed text-muted">
            {isApp ? "A browser on your account removed this app." : "Another browser on your account removed this one."} Link it again or use your recovery key.
          </p>
          <Button className="mt-6" variant="primary" onClick={() => void core.forgetBrowser().then(() => location.reload())}>
            Start over
          </Button>
        </div>
      </div>
    );
  }
  if (phase === "loading") {
    return (
      <div className="grid min-h-dvh place-items-center">
        <Bird className="size-8 animate-pulse-dot text-accent" />
      </div>
    );
  }
  if (phase === "setup") return <Onboarding />;
  return <RouterProvider router={router} />;
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
    <Toasts />
  </StrictMode>,
);
