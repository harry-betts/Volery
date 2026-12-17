// Example requests shown where you start one: system administration first.

/** For one device. */
export const DEVICE_PROMPTS = [
  "How much disk space is free, and what's using the most?",
  "Are there system updates waiting? Don't install anything yet.",
  "Any failed services or recent errors in the logs?",
  "Why is this machine slow right now?",
];

/** For several or all devices (a task). */
export const FLEET_PROMPTS = [
  "Check disk space on every machine and tell me which are nearly full.",
  "Which machines have system updates waiting? Don't install anything yet.",
  "Are any services failing on any machine?",
  "Update every machine and tell me what changed.",
];
