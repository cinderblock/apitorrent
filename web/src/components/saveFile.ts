/** Have the browser save `file` as `name`. */
export function saveFile(file: Blob, name: string) {
  const url = URL.createObjectURL(file);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  // Some browsers start reading it only after the click has returned.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}
