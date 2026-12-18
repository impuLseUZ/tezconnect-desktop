import { toast } from "sonner";
import { ConnectForm } from "@/components/home/ConnectForm";
import { RecentConnections } from "@/components/home/RecentConnections";
import { ThisComputer } from "@/components/home/ThisComputer";
import { YourDevice } from "@/components/home/YourDevice";
import { useDial } from "@/hooks/useDial";
import { useDeviceStore } from "@/stores/device";

/**
 * Home: the two things people come for side by side — "give my ID" and "connect to theirs" —
 * then recent connections, then the quiet facts about this computer.
 */
export function HomePage() {
  const overview = useDeviceStore((s) => s.overview);
  const { dial, starting, busy } = useDial();
  if (!overview) return null;

  const redial = async (remoteId: string) => {
    const failed = await dial(remoteId);
    if (failed) toast.error(failed);
  };

  return (
    <div className="mx-auto w-full max-w-[1040px] px-8 pt-8 pb-10">
      <div className="grid gap-8 @3xl:grid-cols-2 @3xl:gap-0 @3xl:divide-x @3xl:divide-border">
        <div className="@3xl:pr-10">
          <YourDevice overview={overview} />
        </div>
        <div className="border-t border-border pt-8 @3xl:border-t-0 @3xl:pt-0 @3xl:pl-10">
          <ConnectForm />
        </div>
      </div>

      <div className="mt-12">
        <RecentConnections onRedial={(id) => void redial(id)} disabled={busy || starting} />
      </div>

      <div className="mt-12">
        <ThisComputer overview={overview} />
      </div>
    </div>
  );
}
