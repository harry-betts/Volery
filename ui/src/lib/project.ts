// Where Volery lives online.

export const REPO_URL = "https://github.com/harry-betts/Volery";
export const ISSUES_URL = `${REPO_URL}/issues`;
/** The device installer, straight from the repository. Your server also serves a copy at /download/install.sh. */
export const INSTALL_SCRIPT_URL = "https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.sh";
/** The Windows device installer (PowerShell). Your server also serves a copy at /download/install.ps1. */
export const INSTALL_PS1_URL = "https://raw.githubusercontent.com/harry-betts/Volery/main/deploy/install.ps1";

export const RELEASES_URL = `${REPO_URL}/releases/latest`;
/** The newest release, as JSON (GitHub's API answers apps directly; the download page doesn't). */
export const LATEST_RELEASE_API = "https://api.github.com/repos/harry-betts/Volery/releases/latest";
