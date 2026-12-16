import { ChevronLeft } from "lucide-react";
import { useNavigate } from "react-router";

/** A pushed screen's way back (phones): to where you came from, or `to` if the app opened here. */
export function BackButton({ to }: { to: string }) {
  const navigate = useNavigate();
  return (
    <button
      type="button"
      className="grid size-11 shrink-0 place-items-center rounded-lg text-accent"
      aria-label="Back"
      onClick={() => (((history.state as { idx?: number } | null)?.idx ?? 0) > 0 ? navigate(-1) : navigate(to, { replace: true }))}
    >
      <ChevronLeft className="size-7" strokeWidth={2} />
    </button>
  );
}
