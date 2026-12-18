import { describe, it, expect } from "vitest";
import type { RoomMemberDto } from "../generated/index.js";
import { MENTION_USER_ATTR, revealSpoiler, sanitizeHtml, sanitizeQuoteHtml } from "./html";

/** Parses sanitized output into an inert document so nothing executes or loads. */
function render(input: string, members: readonly RoomMemberDto[] = []): HTMLElement {
  return new DOMParser().parseFromString(sanitizeHtml(input, members), "text/html").body;
}

function member(
  user_id: string,
  display_name: string | null,
  username: string | null = null,
): RoomMemberDto {
  return { user_id, display_name, username, avatar: null, role: null };
}

describe("sanitizeHtml", () => {
  it("removes script elements and their contents", () => {
    const body = render("<p>hi</p><script>window.pwned = true</script>");

    expect(body.querySelector("script")).toBeNull();
    expect(body.textContent).not.toContain("pwned");
    expect(body.querySelector("p")?.textContent).toBe("hi");
  });

  it("drops javascript: and data: link targets", () => {
    const js = render('<a href="javascript:alert(1)">x</a>');
    const data = render('<a href="data:text/html,<script>x</script>">y</a>');

    expect(js.querySelector("a")?.hasAttribute("href")).toBe(false);
    expect(data.querySelector("a")?.hasAttribute("href")).toBe(false);
  });

  it("keeps http(s) and mailto links", () => {
    const body = render(
      '<a href="https://example.org/a">w</a><a href="mailto:a@example.org">m</a>',
    );
    const hrefs = Array.from(body.querySelectorAll("a")).map((a) => a.getAttribute("href"));

    expect(hrefs).toEqual(["https://example.org/a", "mailto:a@example.org"]);
  });

  it("linkifies plain http(s) text while preserving punctuation", () => {
    const body = render("See https://example.org/a, then https://example.net.");
    expect(Array.from(body.querySelectorAll("a")).map((a) => a.href)).toEqual([
      "https://example.org/a",
      "https://example.net/",
    ]);
    expect(body.textContent).toBe("See https://example.org/a, then https://example.net.");
  });

  it("strips inline style, event handler, data-* and aria-* attributes", () => {
    const body = render(
      '<span style="background:url(https://evil.example/)" onmouseover="x()" ' +
        'data-secret="s" aria-label="l" class="c" title="t">z</span>',
    );
    const span = body.querySelector("span");

    expect(span).not.toBeNull();
    for (const name of ["style", "onmouseover", "data-secret", "aria-label"]) {
      expect(span!.hasAttribute(name)).toBe(false);
    }
    expect(span!.getAttribute("class")).toBe("c");
    expect(span!.getAttribute("title")).toBe("t");
  });

  it("removes elements outside the allowlist such as img, iframe and svg", () => {
    const body = render(
      '<img src="https://tracker.example/p.gif"><iframe src="https://evil.example"></iframe>' +
        '<svg><image href="https://x.example/y"/></svg>text',
    );

    expect(body.querySelector("img")).toBeNull();
    expect(body.querySelector("iframe")).toBeNull();
    expect(body.querySelector("svg")).toBeNull();
    expect(body.textContent).toContain("text");
  });

  it("keeps allowed formatting tags", () => {
    const body = render("<p><strong>bold</strong> and <code>x</code></p>");

    expect(body.querySelector("strong")?.textContent).toBe("bold");
    expect(body.querySelector("code")?.textContent).toBe("x");
  });

  it("keeps the Matrix spoiler marker on spans with keyboard and ARIA semantics", () => {
    const body = render('<p>a <span data-mx-spoiler="why">secret</span> b</p>');
    const span = body.querySelector("span");

    expect(span?.hasAttribute("data-mx-spoiler")).toBe(true);
    expect(span?.getAttribute("tabindex")).toBe("0");
    expect(span?.getAttribute("role")).toBe("button");
    expect(span?.getAttribute("aria-expanded")).toBe("false");
    expect(span?.getAttribute("aria-label")).toBe("Reveal spoiler: why");
  });

  it("uses a generic spoiler label when data-mx-spoiler has no reason or whitespace only", () => {
    const empty = render("<span data-mx-spoiler>secret</span>").querySelector("span");
    const blank = render('<span data-mx-spoiler="   ">secret</span>').querySelector("span");

    expect(empty?.getAttribute("aria-label")).toBe("Reveal spoiler");
    expect(blank?.getAttribute("aria-label")).toBe("Reveal spoiler");
  });

  it("strips author-supplied aria-* and role attributes even on spoilers", () => {
    const body = render(
      '<span role="link" aria-label="spoof" aria-hidden="true" tabindex="0">normal</span>' +
        '<span data-mx-spoiler="plot" role="link" aria-label="spoof" aria-expanded="true" aria-describedby="x" tabindex="-1">secret</span>',
    );
    const [normal, spoiler] = Array.from(body.querySelectorAll("span"));

    for (const attr of ["role", "aria-label", "aria-hidden", "tabindex"]) {
      expect(normal?.hasAttribute(attr)).toBe(false);
    }
    expect(spoiler?.getAttribute("role")).toBe("button");
    expect(spoiler?.getAttribute("tabindex")).toBe("0");
    expect(spoiler?.getAttribute("aria-expanded")).toBe("false");
    expect(spoiler?.getAttribute("aria-label")).toBe("Reveal spoiler: plot");
    expect(spoiler?.hasAttribute("aria-describedby")).toBe(false);
  });

  it("removes nested links inside unrevealed spoilers from the tab order until revealed", () => {
    const body = render(
      '<span data-mx-spoiler="link">see <a href="https://example.org/x">docs</a></span>',
    );
    const spoiler = body.querySelector("span") as HTMLElement;
    const link = spoiler.querySelector("a") as HTMLAnchorElement;

    expect(link.getAttribute("tabindex")).toBe("-1");

    expect(revealSpoiler(spoiler)).toBe(true);
    expect(spoiler.hasAttribute("data-revealed")).toBe(true);
    expect(spoiler.getAttribute("aria-expanded")).toBe("true");
    expect(spoiler.hasAttribute("aria-label")).toBe(false);
    expect(spoiler.getAttribute("tabindex")).toBe("0");
    expect(link.hasAttribute("tabindex")).toBe(false);

    // Repeating reveal on an already-revealed spoiler is a no-op.
    expect(revealSpoiler(spoiler)).toBe(false);
  });

  it("keeps links inside nested unrevealed spoilers out of the tab order when an outer spoiler reveals", () => {
    const body = render(
      '<span data-mx-spoiler="outer">outer <a href="https://example.org/a">a</a> ' +
        '<span data-mx-spoiler="inner"><a href="https://example.org/b">b</a></span></span>',
    );
    const [outer, inner] = Array.from(body.querySelectorAll("span")) as HTMLElement[];
    const [outerLink, innerLink] = Array.from(body.querySelectorAll("a"));

    expect(outerLink.getAttribute("tabindex")).toBe("-1");
    expect(innerLink.getAttribute("tabindex")).toBe("-1");

    revealSpoiler(outer);
    expect(outerLink.hasAttribute("tabindex")).toBe(false);
    expect(innerLink.getAttribute("tabindex")).toBe("-1");

    revealSpoiler(inner);
    expect(innerLink.hasAttribute("tabindex")).toBe(false);
  });

  it("still drops other data attributes", () => {
    const body = render('<span data-evil="1">x</span>');

    expect(body.querySelector("span")?.hasAttribute("data-evil")).toBe(false);
  });

  it("preserves literal newlines and indentation in multi-line formatted bodies without adding whitespace", () => {
    const members = [member("u201", "Jonas Weber", "jonas")];
    const input =
      "Kế hoạch:\n" +
      "- Giao diện\n" +
      "  - Sửa lỗi hiển thị\n" +
      "\n" +
      "- Kiểm tra ( @Jonas Weber )\n" +
      "  - Cập nhật tài liệu\n" +
      "\n" +
      "Nhánh: fix/newlines#42";

    const out = sanitizeHtml(input, members);
    expect(out).toBe(
      "Kế hoạch:\n" +
        "- Giao diện\n" +
        "  - Sửa lỗi hiển thị\n" +
        "\n" +
        '- Kiểm tra ( <button type="button" class="alloy-pill" data-mention-user="u201">@Jonas Weber</button> )\n' +
        "  - Cập nhật tài liệu\n" +
        "\n" +
        "Nhánh: fix/newlines#42",
    );

    const body = render(input, members);
    expect(body.textContent).toBe(input);
    expect(body.querySelector("button.alloy-pill")?.textContent).toBe("@Jonas Weber");
  });

  it("keeps newlines intact across pre, blockquote and links without doubling up", () => {
    const input =
      'Intro\n<blockquote>quote 1\nquote 2</blockquote>\n<pre><code>let x = 1;\nlet y = 2;</code></pre>\n<a href="https://example.org">line 1\nline 2</a>';
    const out = sanitizeHtml(input, []);

    expect(out).toBe(input);
  });
});

describe("mentions", () => {
  it("marks a matrix.to mention so it can be drawn as a pill", () => {
    const body = render('<a href="https://matrix.to/#/@alice:example.org">Alice</a>');

    expect(body.querySelector("a")?.getAttribute("class")).toBe("alloy-pill");
    expect(body.querySelector("a")?.getAttribute("href")).toBe(
      "https://matrix.to/#/@alice:example.org",
    );
  });

  it("marks an encoded room mention as well", () => {
    const body = render('<a href="https://matrix.to/#/%23general%3Aexample.org">#general</a>');

    expect(body.querySelector("a")?.getAttribute("class")).toContain("alloy-pill");
  });

  it("leaves an ordinary link a link", () => {
    const body = render('<a href="https://example.org/docs">docs</a>');

    expect(body.querySelector("a")?.hasAttribute("class")).toBe(false);
  });

  it("wraps an @mention inside formatting tags using DOM nodes", () => {
    const members = [member("u101", "Hồ Tiến", "hodtien")];
    const body = render("<b>đúng không @hodtien</b>", members);

    const button = body.querySelector("b > button.alloy-pill");
    expect(button?.textContent).toBe("@hodtien");
    expect(button?.getAttribute("type")).toBe("button");
    expect(button?.getAttribute(MENTION_USER_ATTR)).toBe("u101");
  });

  it("colours unmatched or unloaded @mentions as non-clickable spans and skips email addresses", () => {
    const body = render("<b>hi @hodtien mail a@b.com</b>", []);

    expect(body.querySelector("button.alloy-pill")).toBeNull();
    const pills = Array.from(body.querySelectorAll("span.alloy-pill"));
    expect(pills.map((el) => el.textContent)).toEqual(["@hodtien"]);
    expect(body.textContent).toBe("hi @hodtien mail a@b.com");
  });

  it("leaves @tokens inside code, pre and existing links untouched", () => {
    const members = [member("u101", "Hồ Tiến", "hodtien")];
    const body = render(
      '<code>@hodtien</code><pre>@hodtien</pre><a href="https://example.org">see @hodtien</a>',
      members,
    );

    expect(body.querySelectorAll(".alloy-pill")).toHaveLength(0);
    expect(body.querySelector("code")?.textContent).toBe("@hodtien");
    expect(body.querySelector("pre")?.textContent).toBe("@hodtien");
    expect(body.querySelector("a")?.textContent).toBe("see @hodtien");
  });

  it("turns a tg://user?id=N link into a clickable mention pill and drops its href", () => {
    const body = render('alo <a href="tg://user?id=12345">Khánh Tuấn</a> ơi');

    expect(body.querySelector("a")).toBeNull();
    const pill = body.querySelector("button.alloy-pill");
    expect(pill).not.toBeNull();
    expect(pill?.textContent).toBe("Khánh Tuấn");
    expect(pill?.getAttribute("type")).toBe("button");
    expect(pill?.getAttribute(MENTION_USER_ATTR)).toBe("u12345");
    expect(pill?.hasAttribute("href")).toBe(false);
  });

  it("refuses other tg:// links and author-supplied data-mention-user attributes", () => {
    const body = render(
      '<a href="tg://resolve?domain=evil">bad</a>' +
        '<a href="tg://user?id=0">zero</a>' +
        '<a data-mention-user="u999">spoof</a>' +
        '<a href="tg://user?id=42" data-mention-user="u999">real</a>',
    );

    expect(body.querySelectorAll("a[href]")).toHaveLength(0);
    const pills = Array.from(body.querySelectorAll(`[${MENTION_USER_ATTR}]`));
    expect(pills).toHaveLength(1);
    expect(pills[0]?.textContent).toBe("real");
    expect(pills[0]?.getAttribute(MENTION_USER_ATTR)).toBe("u42");
  });

  it("never turns HTML-looking text near an @mention into markup", () => {
    const members = [member("u101", "Hồ Tiến", "hodtien")];
    const body = render("hi @hodtien &lt;img src=x onerror=alert(1)&gt;", members);

    expect(body.querySelector("img")).toBeNull();
    expect(body.querySelector("button.alloy-pill")?.textContent).toBe("@hodtien");
    expect(body.textContent).toBe("hi @hodtien <img src=x onerror=alert(1)>");
  });

  it("keeps clickable mentions inside unrevealed spoilers out of the tab order until revealed", () => {
    const members = [member("u101", "Hồ Tiến", "hodtien")];
    const body = render('<span data-mx-spoiler="who">ask @hodtien</span>', members);
    const spoiler = body.querySelector("span[data-mx-spoiler]") as HTMLElement;
    const mention = spoiler.querySelector("button.alloy-pill") as HTMLButtonElement;

    expect(mention.getAttribute("tabindex")).toBe("-1");
    expect(revealSpoiler(spoiler)).toBe(true);
    expect(mention.hasAttribute("tabindex")).toBe(false);
  });
});

describe("sanitizeQuoteHtml", () => {
  function renderQuote(input: string, members: readonly RoomMemberDto[] = []): HTMLElement {
    return new DOMParser().parseFromString(sanitizeQuoteHtml(input, members), "text/html").body;
  }

  it("keeps a mention looking like one, but not clickable, inside the card", () => {
    const body = renderQuote('<a href="https://matrix.to/#/@bob:example.org">Bob</a> said hi');

    expect(body.querySelector("a")).toBeNull();
    expect(body.querySelector("span.alloy-pill")?.textContent).toBe("Bob");
  });

  it("renders tg://user?id= and formatted @mentions as non-clickable pills in quotes", () => {
    const members = [member("u101", "Hồ Tiến", "hodtien")];
    const body = renderQuote(
      'alo <a href="tg://user?id=12345">Khánh Tuấn</a> và <b>@hodtien</b>',
      members,
    );

    expect(body.querySelector("a")).toBeNull();
    expect(body.querySelector("button")).toBeNull();
    expect(body.querySelector(`[${MENTION_USER_ATTR}]`)).toBeNull();
    const pills = Array.from(body.querySelectorAll("span.alloy-pill"));
    expect(pills.map((el) => el.textContent)).toEqual(["Khánh Tuấn", "@hodtien"]);
  });

  it("drops block markup so an excerpt stays one run of text", () => {
    const body = renderQuote("<ul><li>a</li></ul><p>b</p>");

    expect(body.querySelector("ul")).toBeNull();
    expect(body.querySelector("p")).toBeNull();
    expect(body.textContent).toBe("ab");
  });

  it("still refuses scripts and javascript: targets", () => {
    const body = renderQuote('<script>x()</script><a href="javascript:alert(1)">y</a>');

    expect(body.querySelector("script")).toBeNull();
    expect(body.textContent).not.toContain("x()");
  });

  it("does not emit focusable spoiler buttons inside quoted excerpts", () => {
    const body = renderQuote('before <span data-mx-spoiler="why">secret</span> after');
    const spoiler = body.querySelector("span[data-mx-spoiler]");

    expect(spoiler).not.toBeNull();
    for (const attr of ["tabindex", "role", "aria-expanded", "aria-label"]) {
      expect(spoiler!.hasAttribute(attr)).toBe(false);
    }
  });
});
