// The main window: the bots in the sidebar, the conversation and the message being written.
import { html, useEffect, useLayoutEffect, useRef, useState } from "./preact.js";
import { act, installUpdate, onNewBot, openWindow, pickImages, showSidebar, start, useElevenLabs, useUpdate } from "./app.js";
import { Alert, BotMenu, DeleteBot, NewBot, othersAlert, Sidebar } from "./bots.js";
import { Approvals, Composer } from "./composer.js";
import { Face, nextAppearance, Portrait } from "./face.js";
import { Icon } from "./icons.js";
import { Images } from "./images.js";
import { DictationControls, HangUpButton, HotkeyLabel, isDirect, isMac, MicrophoneButton, Middle, MuteButton, Notice, Round, SoundLevel, WindowButtons } from "./parts.js";
import { Copy, Markdown } from "./markdown.js";
import { Tagged } from "./tags.js";

const narrow = matchMedia("(max-width: 540.9px)");

/** The view for the window while it shows another chat than the one the call is with, whose bot is `caller`. */
function glancing(view, caller) {
  const { bot, lines } = view.glance;
  const status = lines ? `On a call with ${caller.name}` : "Opening chat…";
  return { ...view, current: bot, lines: lines ?? [], contact: null, phase: { is: "glancing" }, mood: "awake", status };
}

function Main({ view: now, open }) {
  const caller = now.glance && now.bots.find((it) => it.id === now.current), view = caller ? glancing(now, caller) : now;
  const bot = view.bots.find((it) => it.id === view.current), isBroken = view.phase.is === "broken";
  const [sidebar, setSidebar] = useState(() => localStorage.getItem("showBotSidebar") !== "false");
  const speech = useElevenLabs(), [dismissed, dismiss] = useState(null);
  const [compact, setCompact] = useState(narrow.matches);
  const [appearance, setAppearance] = useState(() => open === "newBot" ? nextAppearance(view.bots) : null);
  const isMaking = appearance != null;
  const make = () => setAppearance((current) => current ?? nextAppearance(view.bots));
  const cancel = () => setAppearance(null);
  const [leaving, setLeaving] = useState(null);
  const update = useUpdate();
  const showsSidebar = !compact && sidebar;
  const toggleSidebar = () => {
    if (compact) return document.querySelector(".toggle").click();
    localStorage.setItem("showBotSidebar", !showsSidebar);
    setSidebar(!showsSidebar);
  };
  const canAttach = !caller && !isBroken && !view.draft.isImporting && !view.draft.isSending && view.draft.images.length < 8;

  useEffect(() => {
    const change = () => setCompact(narrow.matches);
    narrow.addEventListener("change", change);
    return () => narrow.removeEventListener("change", change);
  }, []);

  useEffect(() => void showSidebar(showsSidebar), [showsSidebar]);

  const fromMenu = useRef();
  fromMenu.current = () => view.isUsable && make();
  useEffect(() => {
    const stop = onNewBot(() => fromMenu.current());
    return () => stop?.then((it) => it());
  }, []);

  useLayoutEffect(() => {
    if (!isMaking) document.querySelector(".writing textarea")?.focus({ preventScroll: true });
  }, [isMaking]);

  useLayoutEffect(() => {
    const press = (event) => {
      if (document.querySelector("dialog") || event.isComposing) return;
      if (isMaking && event.key === "Escape") {
        event.preventDefault();
        cancel();
        return;
      }
      if (!(isMac ? event.metaKey : event.ctrlKey) || event.altKey) return;
      const key = event.key.toLowerCase();
      if (key === "n" && event.shiftKey) view.isUsable && make();
      else if (!isMaking && key === "n") view.isUsable && !caller && act("newConversation");
      else if (!isMaking && key === "o") canAttach && pickImages();
      else if (key === ",") openWindow("settings");
      else if (key === "s" && isMac && event.ctrlKey) toggleSidebar();
      else return;
      event.preventDefault();
    };
    addEventListener("keydown", press);
    return () => removeEventListener("keydown", press);
  });

  const updateLabel = update && `Restart to update to ${update.version}`;
  const updateButton = update && html`<button class="start update" aria-label=${updateLabel} title=${updateLabel} disabled=${update.isInstalling} onClick=${installUpdate}>
    ${update.isInstalling ? "Updating…" : "Update"}
  </button>`;
  return html`
    <div class=${`window ${showsSidebar ? "with-sidebar" : ""} ${compact ? "compact" : ""}`}>
      ${showsSidebar && html`<${Sidebar} view=${view} creating=${isMaking} onMake=${make} onCancel=${cancel} onDelete=${setLeaving}>${updateButton}</${Sidebar}>`}
      <${Header} view=${view} bot=${bot} caller=${caller} compact=${compact} open=${open} appearance=${appearance} alert=${showsSidebar ? null : othersAlert(view)}
          onMake=${make} onCancel=${cancel} onDelete=${setLeaving} onSidebar=${toggleSidebar}>
        ${!showsSidebar && updateButton}
      </${Header}>
      <main>
        <div class="conversation" inert=${isMaking}>
          ${view.lines.length ? html`<${Transcript} key=${bot.id} view=${view} bot=${bot} />` : html`<${Welcome} view=${view} bot=${bot} isBroken=${isBroken} />`}
          ${view.problem && html`<${Notice} text=${view.problem} dismiss=${() => act("dismissProblem")} />`}
          ${speech?.enabled && speech.problem && speech !== dismissed && html`
            <${Notice} text="ElevenLabs paused. Using your local voice." dismiss=${() => dismiss(speech)}>
              <button class="link" onClick=${() => openWindow("settings")}>Settings</button>
            </${Notice}>`}
          ${view.agents?.approvals.length > 0 && html`<${Approvals} approvals=${view.agents.approvals} />`}
          ${isBroken && isDirect(view) ? html`<div class="try">
              <button class="push large" onClick=${() => act("runWith", { runner: "t3Code" })}>Use T3 Code</button>
              <button class="push large default" onClick=${() => act("tryAgain")}>Try Again</button>
            </div>`
            : isBroken ? html`<button class="push large default try" onClick=${() => act("tryAgain")}>Try Again</button>`
            : caller ? html`<div class="elsewhere"><span>You’re on a call with ${caller.name}.</span>
                <button class="push large default" aria-label=${`Switch the call to ${bot.name}`} disabled=${!view.isUsable} onClick=${() => act("putThrough", { id: bot.id })}><span>Switch to ${bot.name}</span></button></div>`
            : html`<${Composer} key=${`composer ${bot.id}`} view=${view} bot=${bot} canAttach=${canAttach} open=${open} />`}
        </div>
        ${isMaking && html`<${NewBot} view=${view} speech=${speech} appearance=${appearance} onChange=${setAppearance} onClose=${cancel} />`}
      </main>
      ${leaving && html`<${DeleteBot} bot=${leaving} onClose=${() => setLeaving(null)} />`}
    </div>`;
}

/** `alert` is what the hidden bots have for the user, shown on the button that brings them back. `caller` is the bot on
 * the line while the window shows another one. */
function Header({ view, bot, caller, compact, open, appearance, alert, onMake, onCancel, onDelete, onSidebar, children }) {
  const [menu, setMenu] = useState(null);
  const picker = useRef(), phase = view.phase.is;
  const showsLevel = view.isHandsFree || phase === "dictating" || phase === "listening", isUnderName = compact && showsLevel && !caller;
  useEffect(() => { if (open === "bots") setMenu(picker.current); }, []);
  const choose = (event) => setMenu(event.currentTarget);
  const label = (compact ? "Show bots" : "Toggle Sidebar") + (alert ? ", another bot has something for you" : "");

  return html`
    <header data-tauri-drag-region>
      <button class="tool toggle" aria-label=${label} title=${label} aria-haspopup=${compact ? "dialog" : null} onClick=${compact ? choose : onSidebar}>
        <${Icon} name="sidebar" size=${17} /><${Alert} kind=${alert} hidden />
      </button>
      ${appearance ? html`
        <div class="creation-title" data-tauri-drag-region><${Face} bot=${appearance} size=${24} still />New Bot</div>
      ` : html`
          <button class="picker" ref=${picker} aria-label=${`Switch bots, ${bot.name}, ${view.status}`} aria-haspopup="dialog" title="Switch bots or create a bot" onClick=${choose}>
            <${Face} bot=${bot} mood=${view.mood} size=${28} live />
            <span class=${`who ${isUnderName ? "fixed" : ""}`}>
              <strong><${Middle} text=${bot.name} shrinks /></strong>
              ${isUnderName && !view.isMuted
                ? html`<${SoundLevel} bot=${bot} title=${view.status} />`
                : phase !== "ready" && view.isUsable && !(compact && caller) && html`<small><${Middle} text=${view.isMuted && phase === "listening" ? "Muted" : view.status} shrinks /></small>`}
            </span>
            <${Icon} name="down" size=${10} />
          </button>`}
      <div class="call" data-tauri-drag-region>
        ${!compact && showsLevel && html`<${SoundLevel} bot=${caller ?? bot} title=${view.status} />`}
        ${view.isHandsFree ? html`<span class="pair"><${MuteButton} view=${view} size=${30} /><${HangUpButton} size=${30} /></span>`
            : phase === "listening" ? html`<${Round} size=${30} icon="up" kind="prominent" label="Send Recording" onClick=${() => act("sendRecording")} />`
            : view.isDictating ? appearance && html`<${DictationControls} view=${view} size=${30} />`
            : appearance ? null
            : !view.hasMicrophone ? html`<${MicrophoneButton} size=${30} />`
            : html`<button class="start" aria-label="Start Hands-free" title="Start a hands-free call" disabled=${!view.isUsable} onClick=${() => act("startCall")}><${Icon} name="phone" size=${12} />${!compact && "Hands-free"}</button>`}
      </div>
      ${children}
      ${appearance ? html`<button class="cancel" title="Cancel (Esc)" onClick=${onCancel}>Cancel</button>` : html`
        <button class="tool compose" aria-label="New Conversation" title="New Conversation" disabled=${!view.isUsable || caller} onClick=${() => act("newConversation")}><${Icon} name="compose" size=${17} /></button>
        <button class="tool gear" aria-label="Settings" title="Settings" onClick=${() => openWindow("settings")}><${Icon} name="gear" size=${16.5} /></button>`}
      <${WindowButtons} />
      ${menu && html`<${BotMenu} by=${menu} onSwitch=${onCancel} view=${view} onMake=${onMake} onDelete=${onDelete} onClose=${() => setMenu(null)} />`}
    </header>`;
}

/** Shows as much as there's room for. */
function Welcome({ view, bot, isBroken }) {
  const place = useRef(), [height, setHeight] = useState(Infinity);
  useLayoutEffect(() => {
    const measure = () => setHeight(place.current.clientHeight);
    measure();
    const watcher = new ResizeObserver(measure);
    watcher.observe(place.current);
    return () => watcher.disconnect();
  }, []);
  const ready = view.phase.is === "ready";
  return html`<div class="welcome" ref=${place}>
    ${height >= (ready || isBroken ? 230 : 186) ? html`
      <${Portrait} bot=${bot} mood=${view.mood} size=${96} live />
      ${ready ? html`<h1>How can I help?</h1>
          <p class="hint">${!view.hasMicrophone ? "Type a message or attach an image" : view.hasHotkey ? html`Hold <${HotkeyLabel} keys=${view.shortcut} /> to talk from anywhere` : "Pick a hotkey in settings to talk from anywhere"}</p>`
        : isBroken ? html`<h2>Couldn’t start ${bot.name}</h2><p class="selectable">${view.status}</p>`
        : html`<h3 role="status">${view.status}</h3>`}`
    : height >= 74 && html`<div class="short"><${Face} bot=${bot} mood=${view.mood} size=${50} live /><span class="selectable">${view.status}</span></div>`}
  </div>`;
}

function Transcript({ view, bot }) {
  const place = useRef(), isAtEnd = useRef(true);
  const [away, setAway] = useState(false);
  const scroll = () => {
    const node = place.current;
    isAtEnd.current = node.scrollHeight - node.scrollTop - node.clientHeight < 12;
    setAway(!isAtEnd.current);
  };
  const follow = () => {
    if (isAtEnd.current) place.current.scrollTop = place.current.scrollHeight;
    scroll();
  };
  // Pictures and the size of the window change the height too.
  useLayoutEffect(() => {
    const watcher = new ResizeObserver(follow);
    watcher.observe(place.current);
    watcher.observe(place.current.firstElementChild);
    return () => watcher.disconnect();
  }, []);
  const latest = () => {
    isAtEnd.current = true;
    follow();
  };
  const pause = () => { isAtEnd.current = false; };

  return html`<div class="timeline"><div class="transcript" ref=${place} onScroll=${scroll} tabindex="-1">
    <div role="log">
      ${view.lines.map((line, i) => html`<${Line} key=${line.id} line=${line} previous=${view.lines[i-1]?.kind.type} pause=${pause} bot=${bot} bots=${view.bots} />`)}
      ${view.phase.is === "thinking" && !view.draft.isSending && html`<div class="thinking"><${Icon} name="dots" size=${15} />Thinking…</div>`}
    </div>
    </div>
    ${away && html`<button class="latest" onClick=${latest}><${Icon} name="down" size=${16} />Jump to latest</button>`}
  </div>`;
}

function Fold({ children, pause }) {
  const body = useRef();
  const [tall, setTall] = useState(false), [open, setOpen] = useState(false);
  useLayoutEffect(() => {
    const observer = new ResizeObserver(() => setTall(body.current.offsetHeight > 180));
    observer.observe(body.current);
    return () => observer.disconnect();
  }, []);
  return html`<div class=${tall && !open ? "folded" : ""}><div ref=${body}>${children}</div></div>
    ${tall && html`<button class="more" aria-expanded=${open} onClick=${() => { pause(); setOpen(!open); }}>${open ? "Show less" : "Show more"}</button>`}`;
}

function Line({ line, previous, pause, bot, bots }) {
  const [open, setOpen] = useState(false);
  const { type, name } = line.kind;
  const mine = type === "user", note = type === "note" || type === "news", sent = type === "sent" || type === "sentThread";
  const same = type === previous || (!mine && !note && ["reply", "sent", "sentThread"].includes(previous));
  const time = Date.parse(line.createdAt);
  const images = line.images.length ? html`<${Images} images=${line.images} />`
    : line.imageCount > 0 && html`<div class="image-count"><${Icon} name="photo" size=${12} />${line.imageCount === 1 ? "1 image attached" : `${line.imageCount} images attached`}</div>`;
  const style = mine ? "mine" : note ? "note" : "theirs";
  return html`<div class=${"line " + style + (same ? " same" : "")} aria-label=${mine ? "You" : note ? "Note" : bot.name}>
    ${note ? html`<${Icon} name="note" size=${13} />` : !mine && !same && html`<${Face} bot=${bot} size=${29} still />`}
    <div class=${sent ? "message sent" : "message"}>
      ${note && name && html`<strong>${name}</strong>`}
      ${images}
      ${sent && html`<button class="recipient" aria-expanded=${open} onClick=${() => { pause(); setOpen(!open); }}>
        <${Icon} name=${open ? "down" : "chevron"} size=${14} />Sent to ${name}
        ${!open && html`<span>${line.text}</span>`}
      </button>`}
      ${sent ? open && html`<${Markdown} text=${line.text} />` : line.text && html`<${Fold} pause=${pause}>
        ${mine ? html`<p><${Tagged} text=${line.text} bots=${bots} /></p>` : html`<${Markdown} text=${line.text} />`}
      <//>`}
      <div class="message-tools">
        ${Number.isFinite(time) && html`<time datetime=${line.createdAt}>${new Date(time).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</time>`}
        ${line.text && html`<${Copy} text=${line.text} />`}
      </div>
    </div>
  </div>`;
}

// Clicking a button leaves the cursor in the message, and closing a menu brings it back there.
addEventListener("mousedown", (event) => event.target.closest("button") && event.preventDefault());

start(Main);
