import { Bird } from "lucide-react";
import { useState } from "react";
import { Button, Field, Spinner, inputClass } from "../components/ui";
import { connectTo, parseServer } from "../lib/desktop";

/** The desktop app's first screen: which Volery server to use. */
export function ConnectServer() {
  const [address, setAddress] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    const origin = parseServer(address);
    if (!origin) return setError("That doesn't look like a server address.");
    setBusy(true);
    setError(null);
    try {
      await connectTo(origin);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
  };

  return (
    <div className="grid min-h-dvh place-items-center bg-bg px-4 py-10 shell:h-dvh shell:overflow-y-auto shell:pt-[calc(env(safe-area-inset-top)+1.5rem)]">
      <div className="w-full max-w-[520px]">
        <div className="mb-8 flex items-center gap-2.5">
          <div className="grid size-9 place-items-center rounded-xl bg-accent text-accent-fg">
            <Bird className="size-5" strokeWidth={2.2} />
          </div>
          <span className="text-[19px] font-semibold tracking-[-0.01em]">Volery</span>
        </div>
        <h1 className="text-[26px] font-semibold tracking-[-0.02em]">Connect to your server</h1>
        <p className="mt-2 text-[15px] leading-relaxed text-muted">Enter the address you open Volery at in your browser.</p>
        <form className="mt-6 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
          <Field label="Server address">
            <input
              className={inputClass}
              value={address}
              onChange={(e) => setAddress(e.target.value)}
              placeholder="volery.example.com"
              autoFocus
              inputMode="url"
              spellCheck={false}
              autoCapitalize="off"
            />
          </Field>
          {error && <p className="text-[14px] leading-relaxed text-danger">{error}</p>}
          <Button variant="primary" type="submit" disabled={busy || !address.trim()}>
            {busy ? (
              <>
                <Spinner /> Connecting…
              </>
            ) : (
              "Connect"
            )}
          </Button>
        </form>
      </div>
    </div>
  );
}
