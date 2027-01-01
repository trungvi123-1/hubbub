// Runs before the page is drawn, so the wrong color never flashes when the app opens.
(() => {
  const root = document.documentElement;
  try {
    root.lang = localStorage.getItem("hubbub.lang") || "en";
    const look = JSON.parse(localStorage.getItem("hubbub.look") || "{}");
    if (look.color) root.dataset.color = look.color;
    if (look.mode === "light" || look.mode === "dark") root.dataset.mode = look.mode;
    if (look.layout) root.dataset.layout = look.layout;
    if (look.backdrop) root.dataset.backdrop = look.backdrop;
  } catch {}
  // Parts of the app that only some people need, see `dom::part`. WebAssembly has no import of its own.
  window.hubbubLoad = (address) => import(address);
  // Chrome offers to install the app long before the app itself is there. It asks later, see `outside.rs`.
  const offer = (event) => {
    window.hubbubInstall = event;
    window.dispatchEvent(new Event("hubbub-install"));
  };
  window.addEventListener("beforeinstallprompt", (event) => {
    event.preventDefault();
    offer(event);
  });
  window.addEventListener("appinstalled", () => offer(null));
})();
