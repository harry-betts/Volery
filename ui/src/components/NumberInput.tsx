import { useEffect, useState } from "react";
import { inputClass } from "./ui";

/** A whole-number field that can be cleared while typing. Values in range are
 * passed on as you type; on blur (or Enter) the field settles on a value
 * clamped to [min, max]. */
export function NumberInput({
  value,
  onChange,
  min,
  max,
  ...rest
}: {
  value: number;
  onChange: (n: number) => void;
  min: number;
  max: number;
  "aria-label"?: string;
  disabled?: boolean;
}) {
  const [text, setText] = useState(String(value));
  const [focused, setFocused] = useState(false);
  // Follow outside changes (another device's policy, a reset) while not editing.
  useEffect(() => {
    if (!focused) setText(String(value));
  }, [value, focused]);

  const settle = () => {
    const n = Math.round(Number(text));
    const v = text.trim() === "" || !Number.isFinite(n) ? value : Math.min(max, Math.max(min, n));
    setText(String(v));
    if (v !== value) onChange(v);
  };

  return (
    <input
      {...rest}
      className={inputClass}
      type="number"
      inputMode="numeric"
      min={min}
      max={max}
      value={text}
      onFocus={() => setFocused(true)}
      onChange={(e) => {
        setText(e.target.value);
        const n = Number(e.target.value);
        if (e.target.value.trim() !== "" && Number.isInteger(n) && n >= min && n <= max) onChange(n);
      }}
      onBlur={() => {
        setFocused(false);
        settle();
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter") settle();
      }}
    />
  );
}
