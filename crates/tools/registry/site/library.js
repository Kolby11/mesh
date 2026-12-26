// The library's pages. Everything shown comes from index.json, which holds
// text written by module authors: it reaches the page as text nodes only.
"use strict";
{
  const root = document.documentElement.dataset.root;
  const KINDS = [
    { id: "composition", tab: "Desktops", one: "Desktop", about: "A whole desktop: its panels, services and theme together." },
    { id: "theme", tab: "Themes", one: "Theme", about: "Colours, type and shapes for the desktops and components you use." },
    { id: "ui", tab: "Components", one: "Component", about: "Bars, launchers, panels and widgets." },
    { id: "backend", tab: "Services", one: "Service", about: "Connections to audio, network, power and other parts of your system." },
    { id: "icon-pack", tab: "Icons", one: "Icon pack", about: "Icon sets for every component." },
    { id: "font-pack", tab: "Fonts", one: "Font pack", about: "Typefaces for every component." },
    { id: "sound-pack", tab: "Sounds", one: "Sound pack", about: "Sounds for notifications, alerts and the desktop." },
    { id: "language-pack", tab: "Languages", one: "Language pack", about: "Translations." },
    { id: "library", tab: "Libraries", one: "Library", about: "Shared parts that other modules build on." },
    { id: "interface", tab: "Interfaces", one: "Interface", about: "Contracts between components and services." },
  ];
  const COMPOSITORS = { hyprland: "Hyprland", sway: "Sway", niri: "niri", river: "river", labwc: "labwc", wayfire: "Wayfire" };
  const DISTRIBUTIONS = {
    arch: { name: "Arch", command: "sudo pacman -S --needed" },
    nixos: { name: "NixOS" },
    fedora: { name: "Fedora", command: "sudo dnf install" },
    debian: { name: "Debian, Ubuntu", command: "sudo apt install" },
  };
  const LEVELS = ["high", "elevated", "standard"];

  const own = (object, key) => (Object.hasOwn(object ?? {}, key) ? object[key] : undefined);
  const secure = (url) => typeof url === "string" && url.startsWith("https://");
  const kindOf = (id) => KINDS.find((kind) => kind.id === id) ?? { one: id, tab: id };
  const compositorName = (id) => (id === "*" ? "Other compositors" : own(COMPOSITORS, id) ?? id);

  function el(tag, attributes, ...children) {
    const node = document.createElement(tag);
    for (const [name, value] of Object.entries(attributes ?? {})) {
      if (value === undefined || value === false) continue;
      if (name.startsWith("on")) node.addEventListener(name.slice(2), value);
      else node.setAttribute(name, value === true ? "" : value);
    }
    node.append(...children.flat(Infinity).filter((child) => child !== undefined && child !== null && child !== false));
    return node;
  }

  const remembered = {
    get(key, fallback) {
      try { return localStorage.getItem(`mesh.${key}`) ?? fallback; } catch { return fallback; }
    },
    set(key, value) {
      try { localStorage.setItem(`mesh.${key}`, value); } catch { /* Private windows refuse storage. */ }
    },
  };

  const pageOf = (id) => `${root}m/${id.slice(1)}/index.html`;
  const moduleLink = (index, id) => (own(index.packages, id) ? el("a", { href: pageOf(id) }, id) : el("span", {}, id));
  const current = (pkg) => own(pkg.versions, pkg.latest) ?? {};

  /** A module and everything it needs, with the names the library lacks. */
  function closure(index, ids) {
    const found = new Map();
    const missing = new Set();
    const queue = [...ids];
    while (queue.length) {
      const id = queue.pop();
      if (found.has(id) || missing.has(id)) continue;
      const pkg = own(index.packages, id);
      if (!pkg) { missing.add(id); continue; }
      found.set(id, pkg);
      queue.push(...Object.keys(current(pkg).dependencies ?? {}));
    }
    return { found, missing };
  }

  const designedFor = (pkg) => (pkg.themes ?? []).map((theme) => theme.composition).find(Boolean);

  /** A theme is shown with the desktop it was made for. */
  function everything(index, id) {
    const pkg = own(index.packages, id);
    const desktop = designedFor(pkg);
    return closure(index, desktop && own(index.packages, desktop) ? [id, desktop] : [id]);
  }

  /** How a set of modules works under one compositor. */
  function supportIn(found, compositor) {
    const entries = [];
    for (const [id, pkg] of found) {
      const all = current(pkg).compositors ?? {};
      const entry = own(all, compositor) ?? own(all, "*");
      if (entry) entries.push({ id, support: "full", plugins: [], ...entry });
    }
    const level = ["none", "partial", "full"].find((level) => entries.some((entry) => entry.support === level));
    return { level, entries };
  }

  // ---- Pictures -------------------------------------------------------

  function themeColors(index, id, pkg) {
    const own_ = (pkg.themes ?? []).find((theme) => Object.keys(theme.colors ?? {}).length);
    if (own_) return own_.colors;
    if (pkg.kind !== "composition") return undefined;
    for (const other of Object.keys(current(pkg).dependencies ?? {})) {
      const theme = own(index.packages, other);
      if (theme?.kind === "theme") return themeColors(index, other, theme);
    }
    return undefined;
  }

  const COLOR = /^#[0-9a-f]{6}([0-9a-f]{2})?$/;

  /** A small desktop drawn in a theme's colours, where there is no photo. */
  function drawing(colors) {
    const part = (name, ...children) => el("i", { class: name }, ...children);
    const node = el("div", { class: "drawing", "aria-hidden": "true" },
      part("bar", part("dot"), part("line"), part("line short")),
      part("window", part("title"), part("line"), part("line"), part("line short"), part("button")),
      part("panel", part("line"), part("slider"), part("slider low"), part("chips", part("chip"), part("chip"), part("chip"))));
    for (const [name, value] of Object.entries(colors)) {
      if (COLOR.test(value)) node.style.setProperty(`--${name}`, value);
    }
    return node;
  }

  function cover(index, id, pkg) {
    const shot = coverImage(index, id, pkg);
    if (shot) return el("img", { src: root + shot, alt: "", loading: "lazy", decoding: "async" });
    const colors = themeColors(index, id, pkg);
    return colors && drawing(colors);
  }

  /** A theme borrows the picture of its desktop only if that is what it shows. */
  function coverImage(index, id, pkg) {
    const desktop = own(index.packages, designedFor(pkg) ?? "");
    const shown = desktop && own(current(desktop).dependencies, id) !== undefined;
    return pkg.screenshots?.[0] ?? (shown ? desktop.screenshots?.[0] : undefined);
  }

  // ---- Browsing -------------------------------------------------------

  function browse(index, main) {
    const packages = Object.entries(index.packages);
    const kinds = KINDS.filter((kind) => packages.some(([, pkg]) => pkg.kind === kind.id));
    const query = new URLSearchParams(location.search);
    const state = {
      kind: kinds.some((kind) => kind.id === query.get("kind")) ? query.get("kind") : kinds[0]?.id,
      words: query.get("q") ?? "",
      compositor: query.get("compositor") ?? "",
    };

    const search = el("input", {
      id: "search", type: "search", placeholder: "Search themes, components and services",
      "aria-label": "Search the library", autocomplete: "off", spellcheck: "false",
    });
    search.value = state.words;
    search.addEventListener("input", () => { state.words = search.value; draw(); });

    const listed = new Set(Object.keys(COMPOSITORS).slice(0, 3));
    for (const [, pkg] of packages) {
      for (const name of Object.keys(current(pkg).compositors ?? {})) if (name !== "*") listed.add(name);
    }
    const compositor = el("select", { id: "compositor", "aria-label": "Compositor" },
      el("option", { value: "" }, "Any compositor"),
      [...listed].map((name) => el("option", { value: name }, `Works on ${compositorName(name)}`)));
    compositor.value = listed.has(state.compositor) ? state.compositor : "";
    compositor.addEventListener("change", () => {
      state.compositor = compositor.value;
      if (compositor.value) remembered.set("compositor", compositor.value);
      draw();
    });

    const tabs = el("div", { class: "tabs", role: "group", "aria-label": "Kind of module" });
    const about = el("p", { class: "about", "aria-live": "polite" });
    const results = el("div", { class: "results" });
    main.replaceChildren(
      el("h1", {}, "Find your desktop"),
      el("div", { class: "controls" }, search, compositor),
      tabs, about, results);

    function matching() {
      const words = state.words.toLowerCase().split(/\s+/).filter(Boolean);
      return packages.filter(([id, pkg]) => {
        const text = [id, pkg.description, ...(pkg.keywords ?? []), ...(pkg.themes ?? []).map((theme) => theme.label), ...Object.keys(pkg.implements ?? {})]
          .join(" ").toLowerCase();
        if (!words.every((word) => text.includes(word))) return false;
        return !state.compositor || supportIn(closure(index, [id]).found, state.compositor).level !== "none";
      });
    }

    function draw() {
      const found = matching();
      const count = (kind) => found.filter(([, pkg]) => pkg.kind === kind).length;
      // A search looks everywhere, so an empty tab gives way to one with results.
      const shown = state.words && !count(state.kind) ? kinds.find((kind) => count(kind.id))?.id ?? state.kind : state.kind;
      tabs.replaceChildren(...kinds.map((kind) => el("button", {
        type: "button", "aria-pressed": String(kind.id === shown),
        onclick: () => { state.kind = kind.id; draw(); },
      }, kind.tab, " ", el("span", {}, String(count(kind.id))))));

      const visible = found.filter(([, pkg]) => pkg.kind === shown).sort(([a, left], [b, right]) =>
        Number(Boolean(coverImage(index, b, right))) - Number(Boolean(coverImage(index, a, left))) || a.localeCompare(b));
      about.textContent = visible.length ? kindOf(shown).about ?? "" : "Nothing matches. Try fewer words or another compositor.";
      const pictures = shown === "composition" || shown === "theme";
      results.className = pictures ? "results gallery" : "results list";
      results.replaceChildren(...visible.map(([id, pkg]) => (pictures ? card : row)(index, id, pkg)));

      const next = new URLSearchParams();
      if (state.words) next.set("q", state.words);
      if (state.kind !== kinds[0]?.id) next.set("kind", state.kind);
      if (state.compositor) next.set("compositor", state.compositor);
      history.replaceState(null, "", next.size ? `?${next}` : location.pathname);
    }
    draw();
  }

  /** `@mesh/windows-xp-desktop` → `Windows XP`, cased as its author writes it. */
  function title(id, pkg) {
    if (pkg.themes?.length === 1) return pkg.themes[0].label;
    const words = id.split("/")[1].replace(/-(desktop|theme)$/, "").replaceAll("-", " ");
    const text = [pkg.description ?? "", ...(pkg.themes ?? []).map((theme) => theme.label)].join(" ");
    const at = text.toLowerCase().indexOf(words.toLowerCase());
    const written = at < 0 ? words : text.slice(at, at + words.length);
    return written[0].toUpperCase() + written.slice(1);
  }

  function byline(id, pkg) {
    return `${id.split("/")[0]} · ${pkg.latest}${pkg.bundled ? " · included with MESH" : ""}`;
  }

  function card(index, id, pkg) {
    return el("a", { class: "card", href: pageOf(id) },
      el("div", { class: "cover" }, cover(index, id, pkg)),
      el("h2", {}, title(id, pkg)),
      el("p", {}, pkg.description ?? ""),
      el("small", {}, byline(id, pkg)));
  }

  function row(index, id, pkg) {
    return el("a", { class: "row", href: pageOf(id) },
      el("h2", {}, id), el("p", {}, pkg.description ?? ""),
      el("small", {}, pkg.bundled ? "included with MESH" : pkg.latest));
  }

  // ---- One module -----------------------------------------------------

  function command(text) {
    const button = el("button", { type: "button" }, "Copy");
    button.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(text);
        button.textContent = "Copied";
      } catch {
        button.textContent = "Select and copy";
      }
      setTimeout(() => { button.textContent = "Copy"; }, 2000);
    });
    return el("div", { class: "command" }, el("pre", {}, el("code", {}, text)), button);
  }

  const section = (heading, ...children) => el("section", {}, el("h2", {}, heading), ...children);

  function choice(label, key, options, fallback, draw) {
    const saved = remembered.get(key, fallback);
    const body = el("div");
    const buttons = el("div", { class: "choice", role: "group", "aria-label": label });
    const select = (id) => {
      for (const button of buttons.children) button.setAttribute("aria-pressed", String(button.dataset.id === id));
      body.replaceChildren(...[draw(id)].flat(Infinity).filter(Boolean));
    };
    buttons.append(...options.map(([id, name]) => el("button", {
      type: "button", "data-id": id, onclick: () => { remembered.set(key, id); select(id); },
    }, name)));
    select(options.some(([id]) => id === saved) ? saved : options[0][0]);
    return [buttons, body];
  }

  function install(index, id, pkg) {
    const parts = [];
    const desktop = pkg.kind === "composition" ? id : designedFor(pkg);
    const known = desktop && own(index.packages, desktop);
    const use = (composition) => {
      const profile = composition.split("/")[1].replace(/-desktop$/, "");
      return `mesh-shell profile create ${profile} ${composition}\nmesh-shell profile use ${profile}`;
    };
    if (!pkg.bundled) parts.push(command(`mesh-shell install ${id}`), el("p", {}, "It lists what it will add and which permissions it needs before changing anything."));
    if (pkg.kind === "composition") {
      parts.push(el("p", {}, pkg.bundled ? "Included with MESH. Turn it on with:" : "Then turn the desktop on:"), command(use(id)));
    } else if (pkg.kind === "theme") {
      parts.push(el("p", {}, pkg.bundled ? "Included with MESH. " : "", "Choose it in Settings, under Appearance."));
      if (known) {
        if (!known.bundled) parts.push(el("p", {}, "It is made for ", moduleLink(index, desktop), ". To get the whole desktop, install that too."), command(`mesh-shell install ${desktop}`));
        else parts.push(el("p", {}, "It is made for ", moduleLink(index, desktop), ". For the whole desktop, use:"));
        parts.push(command(use(desktop)));
      }
    } else if (pkg.bundled) {
      parts.push(el("p", {}, "Included with MESH. Nothing to install."));
    }
    return section("Install", ...parts);
  }

  function compositors(index, found) {
    const named = new Set(Object.keys(COMPOSITORS).slice(0, 3));
    for (const pkg of found.values()) for (const name of Object.keys(current(pkg).compositors ?? {})) named.add(name);
    named.delete("*");
    const options = [...named, "*"].map((name) => [name, compositorName(name)]);
    const LABELS = { full: "Works fully.", partial: "Works, with gaps.", none: "Does not work here." };
    return section("Your compositor", choice("Compositor", "compositor", options, "hyprland", (name) => {
      const { level, entries } = supportIn(found, name);
      if (!level) return el("p", {}, `Its authors have not said how it works on ${name === "*" ? "other compositors" : compositorName(name)}.`);
      const notes = new Map();
      for (const entry of entries) {
        const text = [entry.version && `Made for ${compositorName(name)} ${entry.version}.`, entry.notes].filter(Boolean).join(" ");
        if (text) notes.set(text, [...(notes.get(text) ?? []), entry.id]);
      }
      const plugins = new Map();
      for (const entry of entries) {
        for (const plugin of entry.plugins ?? []) {
          const known = plugins.get(plugin.name);
          if (!known || (plugin.required && !known.required)) plugins.set(plugin.name, plugin);
        }
      }
      const sorted = [...plugins.values()].sort((a, b) => Number(b.required ?? false) - Number(a.required ?? false));
      return [
        el("p", { class: `level ${level}` }, level === "full" && sorted[0]?.required ? "Works once its plugin is installed." : LABELS[level]),
        notes.size > 0 && el("ul", {}, [...notes].map(([text, users]) => el("li", {}, text, " ", el("small", {}, users.join(", "))))),
        sorted.map((plugin) => el("div", { class: "plugin" },
          el("h3", {}, plugin.name, " ", el("span", { class: plugin.required ? "tag needed" : "tag" }, plugin.required ? "needed" : "recommended")),
          plugin.reason && el("p", {}, plugin.reason),
          Object.keys(plugin.packages ?? {}).length > 0 && el("p", {}, Object.entries(plugin.packages).map(([distribution, name]) => `${own(DISTRIBUTIONS, distribution)?.name ?? distribution}: ${name}`).join(" · ")),
          plugin.install && command(plugin.install),
          secure(plugin.homepage) && el("p", {}, el("a", { href: plugin.homepage, rel: "nofollow noopener" }, "Plugin page")))),
        sorted.length > 0 && el("p", { class: "caution" }, "A compositor plugin runs inside your compositor and must match its version. MESH never installs one for you."),
      ];
    }));
  }

  // Package names end up in a command people paste into a terminal.
  const PACKAGE_NAME = /^[A-Za-z0-9][A-Za-z0-9@._+-]*$/;

  function programs(found) {
    const all = new Map();
    for (const [id, pkg] of found) {
      for (const binary of current(pkg).binaries ?? []) {
        const known = all.get(binary.name);
        if (known) {
          known.optional &&= Boolean(binary.optional);
          known.packages = { ...binary.packages, ...known.packages };
          known.users.push(id);
        } else {
          all.set(binary.name, { ...binary, optional: Boolean(binary.optional), users: [id] });
        }
      }
    }
    if (!all.size) return undefined;
    const list = [...all.values()].sort((a, b) => Number(a.optional) - Number(b.optional) || a.name.localeCompare(b.name));
    return section("Programs it uses", choice("Distribution", "distribution", Object.entries(DISTRIBUTIONS).map(([id, { name }]) => [id, name]), "arch", (id) => {
      const packages = [...new Set(list.map((binary) => own(binary.packages, id)).filter((name) => name && PACKAGE_NAME.test(name)))];
      return [
        packages.length > 0 && command(id === "nixos"
          ? `environment.systemPackages = with pkgs; [ ${packages.join(" ")} ];`
          : `${DISTRIBUTIONS[id].command} ${packages.join(" ")}`),
        el("table", {}, el("tbody", {}, list.map((binary) => el("tr", {},
          el("th", { scope: "row" }, binary.name),
          el("td", {}, binary.reason ?? "", binary.optional && " Optional."),
          el("td", {}, own(binary.packages, id) ?? "no package listed"))))),
      ];
    }));
  }

  function permissions(found) {
    const all = new Map();
    for (const [id, pkg] of found) {
      for (const capability of current(pkg).capabilities ?? []) {
        // One grant per exact command line is precise but unreadable, so
        // they are shown once per program.
        const program = /^exec\.argv:([^:]+):/.exec(capability.id)?.[1];
        const key = program ? `run ${program}` : capability.id;
        const entry = all.get(key) ?? { ...capability, id: key, commands: 0, users: new Set() };
        if (program) {
          entry.commands += 1;
          entry.description = `Run ${program} (${entry.commands} set command${entry.commands === 1 ? "" : "s"})`;
          if (LEVELS.indexOf(capability.level) < LEVELS.indexOf(entry.level)) entry.level = capability.level;
        }
        entry.users.add(id);
        all.set(key, entry);
      }
    }
    const asked = [...all.values()].filter((capability) => capability.level !== "standard")
      .sort((a, b) => LEVELS.indexOf(a.level) - LEVELS.indexOf(b.level) || a.id.localeCompare(b.id));
    const ordinary = all.size - asked.length;
    if (!all.size) return section("Permissions", el("p", {}, "It asks for none."));
    return section("Permissions",
      asked.length
        ? el("table", {}, el("tbody", {}, asked.map((capability) => el("tr", {},
          el("th", { scope: "row" }, el("span", { class: `tag ${capability.level === "high" ? "needed" : ""}` }, capability.level)),
          el("td", {}, capability.description),
          el("td", {}, [...capability.users].slice(0, 3).join(", "), capability.users.size > 3 && ` and ${capability.users.size - 3} more`)))))
        : el("p", {}, "Nothing that needs your approval."),
      ordinary > 0 && el("p", {}, `${asked.length ? "Also " : ""}${ordinary} ordinary permission${ordinary === 1 ? "" : "s"}, such as reading the current theme.`));
  }

  function contents(index, id, { found, missing }) {
    const parts = [...found].filter(([other]) => other !== id);
    if (!parts.length && !missing.size) return undefined;
    return section("What it includes",
      KINDS.map((kind) => {
        const group = parts.filter(([, pkg]) => pkg.kind === kind.id).sort(([a], [b]) => a.localeCompare(b));
        return group.length > 0 && el("details", { open: group.length < 12 && !["library", "interface"].includes(kind.id) },
          el("summary", {}, kind.tab, " ", el("span", {}, String(group.length))),
          el("ul", { class: "parts" }, group.map(([other, pkg]) => el("li", {}, moduleLink(index, other), " ", el("span", {}, pkg.description ?? "")))));
      }),
      missing.size > 0 && el("p", { class: "caution" }, `Not in the library, so this cannot be installed yet: ${[...missing].join(", ")}`));
  }

  function providers(index, found) {
    const provided = new Set([...found.values()].flatMap((pkg) => Object.keys(pkg.implements ?? {})));
    const needed = new Set([...found.values()].flatMap((pkg) => Object.keys(current(pkg).interfaces ?? {})));
    const open = [...needed].filter((name) => !provided.has(name)).sort()
      .map((name) => [name, Object.keys(index.packages).filter((id) => own(index.packages[id].implements, name))])
      .filter(([, candidates]) => candidates.length);
    if (!open.length) return undefined;
    return section("Services it reads from", el("p", {}, "One provider for each. The ones included with MESH are chosen for you."),
      el("table", {}, el("tbody", {}, open.map(([name, candidates]) => el("tr", {},
        el("th", { scope: "row" }, name),
        el("td", {}, candidates.map((id, at) => [at > 0 && ", ", moduleLink(index, id)])))))));
  }

  function themes(pkg) {
    if (!pkg.themes?.length) return undefined;
    return section(pkg.themes.length > 1 ? `${pkg.themes.length} styles` : "Style",
      el("div", { class: "styles" }, pkg.themes.map((theme) => el("div", {},
        el("div", { class: "cover" }, drawing(theme.colors ?? {})),
        el("h3", {}, theme.label),
        el("small", {}, (theme.modes ?? []).join(", "))))),
      pkg.themes[0].fonts?.length > 0 && el("p", {}, `Looks best with ${pkg.themes[0].fonts[0]} installed.`));
  }

  function facts(id, pkg) {
    const date = (seconds) => new Date(seconds * 1000).toLocaleDateString(undefined, { dateStyle: "medium" });
    const versions = Object.entries(pkg.versions).sort(([, a], [, b]) => b.published - a.published);
    const version = current(pkg);
    const source = `${pkg.repository}/tree/${version.revision}${version.path ? `/${version.path}` : ""}`;
    return el("aside", { class: "facts" },
      el("dl", {},
        el("dt", {}, "Made by"), el("dd", {}, id.split("/")[0]),
        el("dt", {}, "Licence"), el("dd", {}, pkg.license ?? "Not stated"),
        el("dt", {}, "Source"), el("dd", {}, secure(pkg.repository) ? el("a", { href: source, rel: "nofollow noopener" }, pkg.repository.slice("https://".length)) : pkg.repository),
        secure(pkg.homepage) && [el("dt", {}, "Website"), el("dd", {}, el("a", { href: pkg.homepage, rel: "nofollow noopener" }, pkg.homepage.slice("https://".length)))],
        el("dt", {}, "Versions"), versions.slice(0, 6).map(([name, entry]) => el("dd", {}, name, entry.published ? ` · ${date(entry.published)}` : "")),
        pkg.keywords?.length > 0 && [el("dt", {}, "Keywords"), el("dd", {}, pkg.keywords.map((word, at) => [at > 0 && ", ", el("a", { href: `${root}index.html?q=${encodeURIComponent(word)}` }, word)]))]),
      !pkg.bundled && el("p", { class: "caution" }, "Published by its author, not by MESH. Read the permissions before you install."));
  }

  function detail(index, main) {
    const id = main.dataset.module;
    const pkg = own(index.packages, id);
    if (!pkg) return;
    const all = everything(index, id);
    const readme = document.getElementById("readme");
    const picture = cover(index, id, pkg);
    main.replaceChildren(...[
      el("div", { class: picture ? "opening" : "opening plain" },
        picture && el("div", { class: "cover large" }, picture),
        el("div", {},
          el("p", { class: "kind" }, kindOf(pkg.kind).one),
          el("h1", {}, title(id, pkg)),
          el("p", { class: "id" }, `${id} ${pkg.latest}`),
          el("p", { class: "lead" }, pkg.description ?? ""),
          install(index, id, pkg))),
      (pkg.screenshots?.length ?? 0) > 1 && el("div", { class: "shots" }, pkg.screenshots.slice(1).map((path) =>
        el("a", { href: root + path }, el("img", { src: root + path, alt: `Screenshot of ${id}`, loading: "lazy" })))),
      el("div", { class: "columns" },
        el("div", { class: "reading" }, [
          compositors(index, all.found), programs(all.found), permissions(all.found), themes(pkg),
          contents(index, id, all), providers(index, all.found),
        ].filter(Boolean), readme && section("From its author", readme)),
        facts(id, pkg)),
    ].filter(Boolean));
  }

  const main = document.getElementById("browse") ?? document.getElementById("module");
  if (main) {
    fetch(`${root}index.json`)
      .then((response) => {
        if (!response.ok) throw new Error(`the server answered ${response.status}`);
        return response.json();
      })
      .then((index) => (main.id === "browse" ? browse : detail)(index, main))
      .catch((error) => main.append(el("p", { class: "notice" }, `The library could not be loaded: ${error.message}. Reload the page to try again.`)));
  }
}
