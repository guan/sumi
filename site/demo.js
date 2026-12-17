// A small copy of the app to try on the page. Nothing is saved or sent.
(() => {
  const demo = document.getElementById("demo");
  const said = document.getElementById("said");
  const input = demo.querySelector("input");
  const VIEWS = [["inbox", "Inbox"], ["open", "Open"], ["done", "完了"]];
  const SEAL_TIME = 650;
  const todo = (view, title, ...labels) => ({ view, title, labels, sealed: false });
  let todos = [
    todo("inbox", "写真を整理する"),
    todo("inbox", "ブログの下書きを仕上げる", "dev"),
    todo("inbox", "母の誕生日プレゼントを探す"),
    todo("open", "請求書を送る", "high-priority", "work"),
    todo("open", "本を図書館に返す"),
    todo("open", "自転車のブレーキを調整する", "home"),
    todo("open", "歯医者を予約する"),
    todo("done", "旅行の宿を取る"),
  ];
  let view = "inbox";
  const selected = { inbox: 0, open: 0, done: 0 };

  const element = (tag, name, text) => {
    const node = document.createElement(tag);
    if (name) node.className = name;
    if (text) node.textContent = text;
    return node;
  };
  const hot = (t) => t.view === "open" && t.labels.includes("high-priority");
  const rows = () => {
    const list = todos.filter((t) => t.view === view);
    return [...list.filter(hot), ...list.filter((t) => !hot(t))];
  };
  const inList = () => demo.contains(document.activeElement) && document.activeElement !== input;

  function render() {
    const list = rows();
    selected[view] = Math.max(0, Math.min(selected[view], list.length - 1));
    demo.querySelector(".tabs").replaceChildren(...VIEWS.map(([id, name]) => {
      const count = todos.filter((t) => t.view === id).length;
      const tab = element("button", "", id === "done" ? name : `${name} ${count}`);
      tab.type = "button";
      tab.setAttribute("aria-pressed", id === view);
      tab.onclick = () => show(id);
      return tab;
    }));
    demo.querySelector(".rows").replaceChildren(...(list.length ? list.map((t, i) => {
      const row = element("li");
      row.classList.toggle("on", inList() && i === selected[view]);
      row.classList.toggle("gap", i > 0 && hot(list[i - 1]) && !hot(t));
      row.classList.toggle("sealed", t.sealed);
      row.classList.toggle("past", view === "done");
      const mark = element("button");
      mark.type = "button";
      mark.setAttribute("aria-label", `${t.title}を${view === "done" ? "再開" : "完了"}`);
      mark.append(element("i", t.sealed || view === "done" ? "seal" : hot(t) ? "ring hot" : "ring"));
      mark.onclick = (event) => { event.stopPropagation(); select(i); toggle(t); };
      row.append(mark, element("span", "", t.title));
      const labels = t.labels.filter((l) => l !== "high-priority").join(" ");
      if (labels) row.append(element("small", "", labels));
      row.onclick = () => select(i);
      return row;
    }) : [element("li", "empty", "ありません")]));
    const hints = document.activeElement === input ? [["enter", "追加"], ["esc", "一覧へ"]] : [
      ["j k", "移動"], ["x", view === "done" ? "再開" : "完了"],
      ...(view === "done" ? [] : [["m", view === "inbox" ? "Openへ" : "Inboxへ"]]),
      ["n", "書く"], ["1 2 3", "切替"],
    ];
    demo.querySelector(".hints").replaceChildren(...hints.map(([key, label]) => {
      const hint = element("span");
      hint.append(element("b", "", key), label);
      return hint;
    }));
  }
  // Rendering replaces the buttons, so keep the keyboard on the window itself.
  function select(index) {
    selected[view] = index;
    demo.focus({ preventScroll: true });
    render();
  }
  function show(next) {
    view = next;
    demo.focus({ preventScroll: true });
    render();
  }
  function toggle(t) {
    if (t.sealed) return;
    if (t.view === "done") {
      t.view = "open";
      said.textContent = `${t.title}を再開しました`;
      return render();
    }
    t.sealed = true;
    said.textContent = `${t.title}を完了しました`;
    render();
    setTimeout(() => {
      t.sealed = false;
      t.view = "done";
      todos = [t, ...todos.filter((other) => other !== t)];
      render();
    }, SEAL_TIME);
  }
  function move(t) {
    if (t.sealed || t.view === "done") return;
    t.view = t.view === "inbox" ? "open" : "inbox";
    said.textContent = `${t.title}を${t.view === "open" ? "Open" : "Inbox"}へ移しました`;
    render();
  }

  demo.querySelector("form").onsubmit = (event) => {
    event.preventDefault();
    const words = input.value.trim().split(/\s+/);
    const isLabel = (word) => /^#[a-z0-9-]+$/i.test(word);
    const title = words.filter((word) => !isLabel(word)).join(" ");
    if (!title) return;
    todos.unshift(todo("inbox", title, ...words.filter(isLabel).map((word) => word.slice(1))));
    input.value = "";
    view = "inbox";
    selected.inbox = 0;
    said.textContent = `${title}を追加しました`;
    render();
  };
  demo.addEventListener("keydown", (event) => {
    if (event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.target === input) {
      if (event.key === "Escape" || event.key === "ArrowDown") {
        event.preventDefault();
        select(selected[view]);
      }
      return;
    }
    const current = rows()[selected[view]];
    const actions = {
      j: () => select(selected[view] + 1), ArrowDown: () => select(selected[view] + 1),
      k: () => select(selected[view] - 1), ArrowUp: () => select(selected[view] - 1),
      x: () => current && toggle(current), m: () => current && move(current),
      n: () => input.focus(), 1: () => show("inbox"), 2: () => show("open"), 3: () => show("done"),
    };
    if (Object.hasOwn(actions, event.key)) {
      event.preventDefault();
      actions[event.key]();
    }
  });
  demo.addEventListener("focusin", (event) => {
    if (event.target === demo || event.target === input) render();
  });
  demo.addEventListener("focusout", (event) => {
    if (!demo.contains(event.relatedTarget)) requestAnimationFrame(render);
  });
  render();

  for (const button of document.querySelectorAll(".cmd button")) {
    button.onclick = async () => {
      try {
        await navigator.clipboard.writeText(button.previousElementSibling.textContent);
        button.textContent = "コピーしました";
      } catch {
        button.textContent = "コピーできません";
      }
      setTimeout(() => { button.textContent = "コピー"; }, 1600);
    };
  }
})();
