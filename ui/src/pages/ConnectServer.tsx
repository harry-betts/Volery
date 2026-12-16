import { useState } from "react";
import { AuthShell, AuthTitle, Logo, authButton, authInput } from "../components/AuthShell";
import { Button, Field, Spinner, inputClass } from "../components/ui";
import { connectTo, parseServer } from "../lib/desktop";
import { usePhone } from "../lib/ios";

/** The apps' first screen: which Volery server to use. */
export function ConnectServer() {
  const [address, setAddress] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const phone = usePhone();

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
    <AuthShell
      footer={
        <Button variant="primary" type="submit" form="connect" disabled={busy || !address.trim()} className={authButton}>
          {busy ? (
            <>
              <Spinner /> Connecting…
            </>
          ) : (
            "Connect"
          )}
        </Button>
      }
    >
      {phone && (
        <div className="mb-6 mt-4">
          <Logo big />
        </div>
      )}
      <AuthTitle sub="Enter the address you open Volery at in your browser.">Connect to your server</AuthTitle>
      <form id="connect" className="mt-6 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
        <Field label="Server address">
          <input
            className={`${inputClass} ${authInput}`}
            value={address}
            onChange={(e) => setAddress(e.target.value)}
            placeholder="volery.example.com"
            autoFocus={!phone}
            inputMode="url"
            enterKeyHint="go"
            autoComplete="url"
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
          />
        </Field>
        {error && <p className="text-[14px] leading-relaxed text-danger">{error}</p>}
      </form>
    </AuthShell>
  );
}
