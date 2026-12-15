import { Link } from "react-router";
import { PermissionCard } from "../components/Chat";
import { Empty, PageHeader } from "../components/ui";
import { endpointName, pendingApprovals, useStore } from "../lib/store";

export function Approvals() {
  const items = useStore(pendingApprovals);
  const names = useStore((s) => Object.fromEntries((s.roster?.endpoints ?? []).map((e) => [e.id, endpointName(s, e.id)])));
  return (
    <div className="mx-auto max-w-3xl px-8 py-8">
      <PageHeader title="Approvals" subtitle="Everything waiting for your decision, across all devices." />
      {items.length === 0 ? (
        <Empty title="Nothing waiting">When an agent wants to do something its device's policy says to ask about, it shows up here.</Empty>
      ) : (
        <div className="flex flex-col gap-6">
          {items.map(({ session, item }) => (
            <div key={item.id}>
              <Link to={`/device/${session.device}/s/${session.id}`} className="mb-2 block text-[13.5px] text-muted hover:text-fg">
                <span className="font-medium text-fg-soft">{names[session.device] ?? "Device"}</span> · {session.title || "Chat"}
              </Link>
              <PermissionCard it={item} session={session} compact />
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
