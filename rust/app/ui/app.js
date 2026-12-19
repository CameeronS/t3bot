// The one place that talks to Rust. Without it, as in `look.sh`, the pages draw `window.demo` instead.
import { html, render, useEffect, useState } from "./preact.js";

const tauri = window.__TAURI__;

/** Sends something the user did, such as `act("switchTo", { id })`. See `Act` in view.rs. */
export const act = (what, more = {}) => tauri ? tauri.core.invoke("act", { act: { do: what, ...more } }) : console.log(what, more);

/** Asks for something only the windows can do, by the name of a command in main.rs. */
const ask = (command, more) => (tauri ? tauri.core.invoke(command, more) : console.log(command, more));
/** Opens `chat` or `settings`. */
export const openWindow = (what) => ask("open_window", { what });
/** Opens a menu on the call bar: the `people` to talk to, or what's possible with the `bar`. */
export const openBarMenu = (what) => ask("open_bar_menu", { what });
/** Hides the call bar until the next time the user leaves T3Bot. */
export const closeBar = () => ask("close_bar");
/** Keeps the window wide enough for the list of bots. */
export const showSidebar = (isShown) => ask("show_sidebar", { isShown });
export const pickImages = () => ask("pick_images");
export const pickIcon = (bot) => ask("pick_icon", { bot });
/** Adds a pasted image to the draft. `file` is what the clipboard event gives. */
export const pasteImage = async (file) => ask("paste_image", { name: file.name, data: [...new Uint8Array(await file.arrayBuffer())] });
export const openMicrophoneSettings = () => ask("open_microphone_settings");
/** The choice between Voice Isolation and the others, on a Mac. */
export const showMicrophoneModes = () => ask("show_microphone_modes");
export const openLink = (address) => ask("open_link", { address });
export const copy = (text) => ask("copy", { text });
/** Minimizes, zooms or closes this window, for where the system's own buttons aren't shown. */
export const thisWindow = tauri?.window.getCurrentWindow();

/** The address of a message's image, or of a bot's icon. */
const address = (path) => (tauri ? tauri.core.convertFileSrc(path, "t3bot") : `t3bot://localhost/${encodeURIComponent(path)}`);
export const imageAddress = (image) => address(`image/${image.id}`);
export const iconAddress = (bot) => `${address(`icon/${bot.id}`)}?${bot.icon}`;

/** The last sounds from the microphone, apart from the view so only what shows them redraws. */
export const levels = { last: window.demo?.levels ?? Array(18).fill(0), watchers: new Set() };
const hear = (level) => {
  levels.last = level === null ? Array(18).fill(0) : [...levels.last.slice(1), level];
  levels.watchers.forEach((tell) => tell(levels.last));
};

/** Calls back with whether files are being dragged over the window. The app takes them when they're dropped. */
export const onDropping = (tell) => tauri?.event.listen("dropping", (event) => tell(event.payload));

/** Calls back when the user chooses New Bot in the Mac's menu bar. */
export const onNewBot = (then) => tauri?.event.listen("menu", then);

/** The version of the running app, for Settings. */
export function useVersion() {
  const [version, setVersion] = useState(window.demo?.version);
  useEffect(() => {
    tauri?.app.getVersion().then(setVersion).catch(console.error);
  }, []);
  return version;
}

/** Key material only travels from the password field to Rust. Status is safe to show in either window. */
export function useElevenLabs() {
  const [status, setStatus] = useState(null);
  useEffect(() => {
    if (!tauri) {
      setStatus({ enabled: false, hasKey: false, voiceId: "", ...window.demo?.elevenlabs });
      return;
    }
    let changed = false;
    const stop = tauri.event.listen("elevenlabs", ({ payload }) => {
      changed = true;
      setStatus(payload);
    });
    stop.then(() => tauri.core.invoke("elevenlabs_settings")).then((saved) => {
      if (!changed) setStatus(saved);
    }).catch(() => setStatus({ problem: "Couldn’t load ElevenLabs settings." }));
    return () => stop.then((it) => it());
  }, []);
  return status;
}

export function saveElevenLabs(settings) {
  if (!tauri) return Promise.reject("ElevenLabs is unavailable in demos.");
  return settings ? tauri.core.invoke("set_elevenlabs", settings) : tauri.core.invoke("forget_elevenlabs");
}

/** The downloaded update waiting to be put in place, as `{ version, isInstalling }`, or null. */
export function useUpdate() {
  const [update, setUpdate] = useState(null);
  useEffect(() => {
    if (!tauri) return;
    const stop = tauri.event.listen("update", (event) => setUpdate(event.payload));
    tauri.core.invoke("update_state").then(setUpdate);
    return () => stop.then((it) => it());
  }, []);
  return update;
}
/** Restarts into the downloaded update. */
export const installUpdate = () => ask("install_update");

/** Keeps `Page` showing what Rust says. `open` is what a demo wants open. */
export async function start(Page) {
  const Root = ({ first }) => {
    const [view, setView] = useState(first);
    useEffect(() => {
      if (!tauri) return;
      const stops = [tauri.event.listen("view", (event) => setView(event.payload)), tauri.event.listen("level", (event) => hear(event.payload))];
      tauri.core.invoke("view").then(setView);
      return () => stops.forEach((stop) => stop.then((it) => it()));
    }, []);
    return html`<${Page} view=${view} open=${window.demo?.open} />`;
  };
  const first = tauri ? await tauri.core.invoke("view") : window.demo.view;
  render(html`<${Root} first=${first} />`, document.body);
}
