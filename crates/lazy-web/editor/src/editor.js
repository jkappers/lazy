// The page editor of Lazy's web client (D57): CodeMirror 6 editing the page's markdown in place.
//
// The markdown is what is stored and what this edits; nothing is converted. What makes it read like
// the page is decoration: headings are large, bold is bold, and the marks that make them (`#`,
// `**`, a link's address) are hidden on every line but the one being written, where they show
// faintly so they can be edited. Task boxes are boxes that tick, a bullet is a bullet, a rule is a
// rule, and a picture of the page's own is drawn when the caret is not in it.
//
// The page script (Rust, `app/wiki.rs`) creates one editor with `create`, hands it the page's text
// with `setDoc` when the page arrives or changes under it, and hears each edit through `onChange`.
// Positions it hands back (the selection) are JavaScript string offsets (UTF-16 units).

import { Annotation, Compartment, EditorSelection, EditorState, StateEffect, StateField } from "@codemirror/state";
import {
  Decoration,
  EditorView,
  ViewPlugin,
  WidgetType,
  drawSelection,
  keymap,
  placeholder as placeholderText,
} from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
// `markdownLanguage` is CommonMark with GitHub's tables, task lists, and strikethrough. `markdown()` would
// also bring HTML, CSS, and JavaScript parsers for HTML blocks, which a page shows as text anyway.
import { markdownKeymap, markdownLanguage } from "@codemirror/lang-markdown";
import { LanguageSupport, syntaxTree } from "@codemirror/language";
import { autocompletion, completionKeymap } from "@codemirror/autocomplete";

const ALERTS = { note: "Note", tip: "Tip", important: "Important", warning: "Warning", caution: "Caution" };
const ALERT_RE = /^(\s*>\s*)\[!(note|tip|important|warning|caution)\]\s*$/i;
const FILE_RE = /^lazy-file:([0-9a-f-]{36})(#.*)?$/i;

// Edits made by `setDoc` are not the person's: they are not reported back.
const fromOutside = Annotation.define();

// ----- Widgets -----

class CheckboxWidget extends WidgetType {
  constructor(checked) {
    super();
    this.checked = checked;
  }
  eq(other) {
    return other.checked === this.checked;
  }
  toDOM() {
    const box = document.createElement("span");
    box.className = "cm-task-box" + (this.checked ? " on" : "");
    box.setAttribute("role", "checkbox");
    box.setAttribute("aria-checked", String(this.checked));
    box.setAttribute("aria-label", this.checked ? "Done" : "To do");
    return box;
  }
  ignoreEvent() {
    return false;
  }
}

class TextWidget extends WidgetType {
  constructor(text, className) {
    super();
    this.text = text;
    this.className = className;
  }
  eq(other) {
    return other.text === this.text && other.className === this.className;
  }
  toDOM() {
    const span = document.createElement("span");
    span.className = this.className;
    span.textContent = this.text;
    return span;
  }
}

class RuleWidget extends WidgetType {
  eq() {
    return true;
  }
  toDOM() {
    const span = document.createElement("span");
    span.className = "cm-rule";
    return span;
  }
}

class ImageWidget extends WidgetType {
  constructor(src, alt, layout) {
    super();
    this.src = src;
    this.alt = alt;
    this.layout = layout;
  }
  eq(other) {
    return other.src === this.src && other.alt === this.alt && other.layout === this.layout;
  }
  toDOM() {
    const img = document.createElement("img");
    img.src = this.src;
    img.alt = this.alt;
    img.loading = "lazy";
    const params = new URLSearchParams(this.layout.replace(/^#/, ""));
    const align = ["left", "center", "right"].includes(params.get("a")) ? params.get("a") : "left";
    const width = ["25", "50", "75", "100"].includes(params.get("w")) ? params.get("w") : "100";
    img.className = `cm-picture al-${align} w${width}`;
    return img;
  }
}

// ----- Live preview -----

// The lines any selection touches, while the editor has focus: their marks show.
function activeLines(view) {
  const lines = new Set();
  if (!view.hasFocus) return lines;
  for (const range of view.state.selection.ranges) {
    const first = view.state.doc.lineAt(range.from).number;
    const last = view.state.doc.lineAt(range.to).number;
    for (let n = first; n <= last; n++) lines.add(n);
  }
  return lines;
}

function decorate(view) {
  const { state } = view;
  const doc = state.doc;
  const active = activeLines(view);
  const isActive = (pos) => active.has(doc.lineAt(pos).number);
  const marks = [];
  // Replacements never overlap: the first one made (the outer node) wins.
  const replaced = [];
  const add = (from, to, deco) => {
    if (deco.point) {
      if (from > to || (from === to && !deco.spec.widget)) return;
      if (replaced.some(([a, b]) => from < b && to > a)) return;
      replaced.push([from, to]);
    } else if (from >= to) {
      return;
    }
    marks.push(deco.range(from, to));
  };
  const lineClass = (pos, className) => marks.push(Decoration.line({ class: className }).range(doc.lineAt(pos).from));
  const hide = Decoration.replace({});
  const dim = Decoration.mark({ class: "cm-md-mark" });
  // A mark: hidden away from the caret, faint on its line.
  const markup = (from, to, withSpace) => {
    let end = to;
    if (withSpace && doc.sliceString(end, end + 1) === " ") end += 1;
    if (isActive(from)) add(from, end, dim);
    else add(from, end, hide);
  };

  for (const { from, to } of view.visibleRanges) {
    syntaxTree(state).iterate({
      from,
      to,
      enter(node) {
        const name = node.name;
        if (/^ATXHeading(\d)$/.test(name)) {
          lineClass(node.from, `cm-h cm-h${name.slice(-1)}`);
        } else if (/^SetextHeading(\d)$/.test(name)) {
          lineClass(node.from, `cm-h cm-h${name.slice(-1)}`);
        } else if (name === "HeaderMark") {
          const line = doc.lineAt(node.from);
          // The `===` under a setext heading stays as it is.
          if (node.from === line.from + line.text.search(/\S/)) markup(node.from, node.to, true);
        } else if (name === "StrongEmphasis") {
          add(node.from, node.to, Decoration.mark({ class: "cm-strong" }));
        } else if (name === "Emphasis") {
          add(node.from, node.to, Decoration.mark({ class: "cm-em" }));
        } else if (name === "Strikethrough") {
          add(node.from, node.to, Decoration.mark({ class: "cm-strike" }));
        } else if (name === "InlineCode") {
          add(node.from, node.to, Decoration.mark({ class: "cm-icode" }));
        } else if (name === "EmphasisMark" || name === "StrikethroughMark") {
          markup(node.from, node.to, false);
        } else if (name === "CodeMark") {
          const parent = node.node.parent;
          if (parent && parent.name === "InlineCode") markup(node.from, node.to, false);
        } else if (name === "Link") {
          const n = node.node;
          const url = n.getChild("URL");
          const address = url ? doc.sliceString(url.from, url.to) : "";
          add(node.from, node.to, Decoration.mark({
            class: address.startsWith("lazy-page:") ? "cm-link cm-page-link" : "cm-link",
            attributes: { "data-href": address },
          }));
          if (!isActive(node.from)) {
            // `[`, and `](address "title")`: everything but the words.
            const marksIn = n.getChildren("LinkMark");
            if (marksIn.length >= 2) {
              add(marksIn[0].from, marksIn[0].to, hide);
              add(marksIn[1].from, node.to, hide);
            }
          } else {
            for (const mark of n.getChildren("LinkMark")) add(mark.from, mark.to, dim);
            if (url) add(url.from, url.to, dim);
          }
          return false;
        } else if (name === "Image") {
          const n = node.node;
          const url = n.getChild("URL");
          const address = url ? doc.sliceString(url.from, url.to) : "";
          const file = FILE_RE.exec(address);
          if (file && !isActive(node.from)) {
            const text = doc.sliceString(node.from, node.to);
            const alt = (/^!\[([^\]]*)\]/.exec(text) || ["", ""])[1];
            add(node.from, node.to, Decoration.replace({
              widget: new ImageWidget(`/v1/attachments/${file[1]}`, alt, file[2] || ""),
            }));
          } else {
            add(node.from, node.to, Decoration.mark({ class: "cm-link cm-image-source" }));
          }
          return false;
        } else if (name === "Blockquote") {
          const first = doc.lineAt(node.from);
          const alert = ALERT_RE.exec(first.text);
          const kind = alert ? alert[2].toLowerCase() : null;
          for (let n = first.number; n <= doc.lineAt(node.to).number; n++) {
            const line = doc.line(n);
            marks.push(Decoration.line({
              class: kind ? `cm-quote cm-alert cm-alert-${kind}` + (n === first.number ? " cm-alert-head" : "") : "cm-quote",
            }).range(line.from));
          }
          if (alert && !isActive(first.from)) {
            add(first.from, first.to, Decoration.replace({ widget: new TextWidget(ALERTS[kind], "cm-alert-label") }));
          }
        } else if (name === "QuoteMark") {
          markup(node.from, node.to, true);
        } else if (name === "ListMark") {
          const item = node.node.parent;
          const task = item && item.getChild("Task");
          const text = doc.sliceString(node.from, node.to);
          if (task) {
            // A task's `-` goes; its box stands in for it.
            if (!isActive(node.from)) add(node.from, node.to + 1, hide);
            else add(node.from, node.to, dim);
          } else if (/^[-*+]$/.test(text) && !isActive(node.from)) {
            add(node.from, node.to, Decoration.replace({ widget: new TextWidget("•", "cm-bullet") }));
          } else {
            add(node.from, node.to, Decoration.mark({ class: "cm-list-mark" }));
          }
        } else if (name === "TaskMarker") {
          const checked = /x/i.test(doc.sliceString(node.from, node.to));
          add(node.from, node.to, Decoration.replace({ widget: new CheckboxWidget(checked) }));
          if (checked) lineClass(node.from, "cm-task-done");
        } else if (name === "FencedCode") {
          const first = doc.lineAt(node.from);
          const last = doc.lineAt(node.to);
          for (let n = first.number; n <= last.number; n++) {
            const edge = n === first.number ? " cm-code-first" : n === last.number ? " cm-code-last" : "";
            marks.push(Decoration.line({ class: "cm-code" + edge }).range(doc.line(n).from));
          }
          const caretInside = [...active].some((n) => n >= first.number && n <= last.number);
          if (!caretInside) {
            const info = node.node.getChild("CodeInfo");
            const language = info ? doc.sliceString(info.from, info.to) : "";
            add(first.from, first.to, Decoration.replace({ widget: new TextWidget(language || "code", "cm-code-label") }));
            if (last.number > first.number && /^\s*(```|~~~)/.test(last.text)) {
              add(last.from, last.to, hide);
              marks.push(Decoration.line({ class: "cm-fold" }).range(last.from));
            }
          }
          return false;
        } else if (name === "HorizontalRule") {
          lineClass(node.from, "cm-hr-line");
          if (!isActive(node.from)) add(node.from, node.to, Decoration.replace({ widget: new RuleWidget() }));
        } else if (name === "Table") {
          for (let n = doc.lineAt(node.from).number; n <= doc.lineAt(node.to).number; n++) {
            marks.push(Decoration.line({ class: "cm-table" }).range(doc.line(n).from));
          }
        } else if (name === "TableDelimiter") {
          add(node.from, node.to, dim);
        }
      },
    });
  }
  return Decoration.set(marks, true);
}

const livePreview = ViewPlugin.fromClass(
  class {
    constructor(view) {
      this.decorations = decorate(view);
    }
    update(update) {
      if (update.docChanged || update.viewportChanged || update.selectionSet || update.focusChanged ||
          syntaxTree(update.startState) !== syntaxTree(update.state)) {
        this.decorations = decorate(update.view);
      }
    }
  },
  {
    decorations: (plugin) => plugin.decorations,
    eventHandlers: {
      // A task box ticks; the edit is one undo step like any other.
      mousedown(event, view) {
        const box = event.target.closest?.(".cm-task-box");
        if (!box || view.state.readOnly) return false;
        const pos = view.posAtDOM(box);
        const text = view.state.doc.sliceString(pos, pos + 3);
        if (!/^\[[ xX]\]$/.test(text)) return false;
        const checked = /x/i.test(text[1]);
        view.dispatch({ changes: { from: pos + 1, to: pos + 2, insert: checked ? " " : "x" } });
        event.preventDefault();
        return true;
      },
    },
  },
);

// ----- Notes: the words they are about, marked -----

const setHighlights = StateEffect.define();
const highlights = StateField.define({
  create: () => Decoration.none,
  update(value, tr) {
    value = value.map(tr.changes);
    for (const effect of tr.effects) {
      if (effect.is(setHighlights)) {
        const mark = Decoration.mark({ class: "cm-note-mark" });
        value = Decoration.set(
          effect.value
            .filter(([from, to]) => from < to && to <= tr.state.doc.length)
            .map(([from, to]) => mark.range(from, to)),
          true,
        );
      }
    }
    return value;
  },
  provide: (field) => EditorView.decorations.from(field),
});

// ----- Typing: marks around the selection, the slash menu, page links -----

function wrap(view, open, close = open) {
  if (view.state.readOnly) return false;
  view.dispatch(view.state.changeByRange((range) => {
    const text = view.state.sliceDoc(range.from, range.to);
    // Wrapped already: unwrap.
    const before = view.state.sliceDoc(range.from - open.length, range.from);
    const after = view.state.sliceDoc(range.to, range.to + close.length);
    if (before === open && after === close) {
      return {
        changes: [{ from: range.from - open.length, to: range.from }, { from: range.to, to: range.to + close.length }],
        range: EditorSelection.range(range.from - open.length, range.to - open.length),
      };
    }
    return {
      changes: { from: range.from, to: range.to, insert: open + text + close },
      range: EditorSelection.range(range.from + open.length, range.to + open.length),
    };
  }));
  return true;
}

function link(view) {
  if (view.state.readOnly) return false;
  const range = view.state.selection.main;
  const text = view.state.sliceDoc(range.from, range.to) || "link";
  const insert = `[${text}](https://)`;
  const urlFrom = range.from + text.length + 3;
  view.dispatch({
    changes: { from: range.from, to: range.to, insert },
    selection: EditorSelection.range(urlFrom, urlFrom + 8),
  });
  return true;
}

// Text that starts on a line of its own, with an empty line after it.
function blockAt(state, pos, text) {
  const line = state.doc.lineAt(pos);
  const before = line.from === pos && line.text.trim() === "" ? "" : "\n\n";
  return before + text + "\n";
}

const SLASH = [
  { label: "Text", detail: "Plain words", insert: "" },
  { label: "Heading 1", detail: "#", insert: "# " },
  { label: "Heading 2", detail: "##", insert: "## " },
  { label: "Heading 3", detail: "###", insert: "### " },
  { label: "Bulleted list", detail: "-", insert: "- " },
  { label: "Numbered list", detail: "1.", insert: "1. " },
  { label: "Task list", detail: "[ ]", insert: "- [ ] " },
  { label: "Quote", detail: ">", insert: "> " },
  { label: "Note", detail: "Callout", insert: "> [!NOTE]\n> " },
  { label: "Tip", detail: "Callout", insert: "> [!TIP]\n> " },
  { label: "Important", detail: "Callout", insert: "> [!IMPORTANT]\n> " },
  { label: "Warning", detail: "Callout", insert: "> [!WARNING]\n> " },
  { label: "Caution", detail: "Callout", insert: "> [!CAUTION]\n> " },
  { label: "Table", detail: "Two columns", insert: "| Column | Column |\n| --- | --- |\n| | |", cursor: 32 },
  { label: "Code block", detail: "```", insert: "```\n\n```", cursor: 4 },
  { label: "Divider", detail: "---", insert: "---\n" },
];

function slashSource(context) {
  const line = context.state.doc.lineAt(context.pos);
  const before = line.text.slice(0, context.pos - line.from);
  const match = /^(\s*)\/([\w ]*)$/.exec(before);
  if (!match) return null;
  const from = line.from + match[1].length;
  return {
    from,
    // The `/` is part of what is typed, so it is part of what the label is matched against.
    options: SLASH.map((item) => ({
      label: "/" + item.label,
      displayLabel: item.label,
      detail: item.detail,
      type: "keyword",
      apply(view, _completion, applyFrom, applyTo) {
        const cursor = applyFrom + (item.cursor ?? item.insert.length);
        view.dispatch({ changes: { from: applyFrom, to: applyTo, insert: item.insert }, selection: { anchor: cursor } });
      },
    })),
    validFor: /^\/[\w ]*$/,
  };
}

function pageLinkSource(pages) {
  return (context) => {
    const word = context.matchBefore(/(^|\s)@[^\s@\]\[]*/);
    if (!word) return null;
    const at = word.text.indexOf("@");
    const from = word.from + at;
    const inCode = syntaxTree(context.state).resolveInner(context.pos, -1);
    for (let n = inCode; n; n = n.parent) if (n.name === "FencedCode" || n.name === "InlineCode") return null;
    return {
      from,
      options: pages().map((page) => ({
        label: "@" + page.title,
        displayLabel: page.title,
        detail: page.space,
        type: "text",
        apply: `[${page.title.replace(/[\[\]]/g, "\\$&")}](lazy-page:${page.id})`,
      })),
      validFor: /^@[^\s@\]\[]*$/,
    };
  };
}

// ----- The editor -----

/**
 * Makes an editor in `parent`.
 * options: { doc, readOnly, placeholder, onChange(text), onOpenLink(address), onFiles(files) }
 */
export function create(parent, options) {
  let pages = [];
  const readOnly = new Compartment();
  const keys = [
    { key: "Mod-b", run: (v) => wrap(v, "**") },
    { key: "Mod-i", run: (v) => wrap(v, "_") },
    { key: "Mod-Shift-x", run: (v) => wrap(v, "~~") },
    { key: "Mod-e", run: (v) => wrap(v, "`") },
    { key: "Mod-Alt-k", run: link },
  ];
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: options.doc ?? "",
      extensions: [
        history(),
        drawSelection(),
        EditorView.lineWrapping,
        new LanguageSupport(markdownLanguage),
        livePreview,
        highlights,
        autocompletion({ override: [slashSource, pageLinkSource(() => pages)], icons: false, closeOnBlur: true }),
        keymap.of([...keys, ...completionKeymap, ...markdownKeymap, ...historyKeymap, ...defaultKeymap, indentWithTab]),
        placeholderText(options.placeholder ?? ""),
        readOnly.of(EditorState.readOnly.of(!!options.readOnly)),
        EditorView.contentAttributes.of({ "aria-label": "Page", spellcheck: "true", autocapitalize: "sentences" }),
        EditorView.updateListener.of((update) => {
          if (update.docChanged && !update.transactions.every((tr) => tr.annotation(fromOutside))) {
            options.onChange?.(update.state.doc.toString());
          }
        }),
        EditorView.domEventHandlers({
          paste(event) {
            const files = event.clipboardData?.files;
            if (files && files.length > 0) {
              event.preventDefault();
              options.onFiles?.(files);
              return true;
            }
            return false;
          },
          drop(event, view) {
            const files = event.dataTransfer?.files;
            if (files && files.length > 0) {
              event.preventDefault();
              const pos = view.posAtCoords({ x: event.clientX, y: event.clientY });
              if (pos != null) view.dispatch({ selection: { anchor: pos } });
              options.onFiles?.(files);
              return true;
            }
            return false;
          },
          // Cmd or Ctrl and a click opens a link; a plain click edits it.
          click(event) {
            if (!(event.metaKey || event.ctrlKey)) return false;
            const target = event.target.closest?.("[data-href]");
            if (!target) return false;
            event.preventDefault();
            options.onOpenLink?.(target.getAttribute("data-href"));
            return true;
          },
        }),
      ],
    }),
  });
  return {
    view,
    /** Replaces the text (a page arrived, or changed under the editor). Not an undoable edit. */
    setDoc(text) {
      if (text === view.state.doc.toString()) return;
      const head = Math.min(view.state.selection.main.head, text.length);
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: text },
        selection: { anchor: head },
        annotations: [fromOutside.of(true)],
      });
    },
    getDoc: () => view.state.doc.toString(),
    setReadOnly(on) {
      view.dispatch({ effects: readOnly.reconfigure(EditorState.readOnly.of(!!on)) });
    },
    focus: () => view.focus(),
    hasFocus: () => view.hasFocus,
    /** The main selection as [from, to], in string offsets. */
    selection() {
      const range = view.state.selection.main;
      return [range.from, range.to];
    },
    /** Writes text as a block of its own at the caret (a file's link). */
    insertBlock(text) {
      const pos = view.state.selection.main.head;
      const insert = blockAt(view.state, pos, text);
      view.dispatch({ changes: { from: pos, insert }, selection: { anchor: pos + insert.length } });
    },
    wrap: (open, close) => wrap(view, open, close),
    link: () => link(view),
    /** The pages `@` offers: [{ id, title, space }]. */
    setPages(list) {
      pages = list;
    },
    /** Marks these ranges ([from, to] string offsets): the words notes are about. */
    setHighlights(ranges) {
      view.dispatch({ effects: setHighlights.of(ranges) });
    },
    destroy: () => view.destroy(),
  };
}
