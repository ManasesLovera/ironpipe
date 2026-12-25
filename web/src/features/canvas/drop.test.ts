import { expect, it } from "vitest";

import { dropTarget } from "./drop";

it("tells empty canvas from the steps and connections drawn inside the pane", () => {
  document.body.innerHTML = `
    <div class="react-flow__pane">
      <div class="react-flow__node" data-id="ticket"><span id="name"></span></div>
      <svg><g class="react-flow__edge"><path id="edge"></path></g></svg>
      <div class="react-flow__edgelabel-renderer"><button id="tool"></button></div>
      <div id="empty"></div>
    </div>
    <div class="react-flow__panel" id="toolbar"></div>`;
  const at = (id: string) => dropTarget(document.getElementById(id));

  expect(at("name")).toEqual({ node: "ticket" });
  expect(at("empty")).toBe("canvas");
  expect([at("edge"), at("tool"), at("toolbar"), dropTarget(null)]).toEqual([null, null, null, null]);
});
