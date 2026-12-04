(() => {
  const root = document.getElementById("litek8s-role-resources");
  const status = root.querySelector("#lk-resource-status");
  let data;
  try {
    data = readBenchmarks(window.litek8sBenchmarks);
  } catch (error) {
    status.setAttribute("role", "alert");
    status.textContent = error.message;
    return;
  }
  const { labels, rows } = data;
  const releaseView = root.dataset.view === "release";
  const viewLink = root.querySelector(".resource-view-link");
  const viewTarget = new URL(viewLink.href);
  root.insertAdjacentHTML("beforeend", `
  <div class="resource-controls" hidden>
    <label class="form-label" id="lk-resource-release-label" hidden>Release and run
      <select id="lk-resource-release" name="release"></select>
    </label>
    <label class="form-label" id="lk-resource-metric-label">Measure
      <select id="lk-resource-metric" name="measure">
        <option value="memory">Memory</option>
        <option value="cpu">CPU</option>
        <option value="size">Binary size</option>
      </select>
    </label>
    <fieldset class="resource-checks" id="lk-resource-phase">
      <legend>Phase</legend>
      <div class="check-options">
        <label><input type="checkbox" value="idle" checked><span>Idle</span></label>
        <label><input type="checkbox" value="peak" checked><span>Peak</span></label>
      </div>
    </fieldset>
    <fieldset class="resource-checks resource-mean-labels">
      <legend>Mean labels</legend>
      <div class="check-options">
        <label><input type="checkbox" value="idle" checked><span>Idle</span></label>
        <label><input type="checkbox" value="peak" checked><span>Peak</span></label>
      </div>
    </fieldset>
    <div class="resource-filter" id="lk-release-filter">
      <div id="lk-release-heading">Releases and runs <span class="filter-count"></span></div>
      <button class="filter-trigger" type="button" popovertarget="lk-release-options" aria-expanded="false"
        aria-labelledby="lk-release-heading lk-release-selection">
        <span class="filter-selection" id="lk-release-selection"></span>
      </button>
      <div class="filter-popup" id="lk-release-options" popover aria-labelledby="lk-release-heading" role="group">
        <div class="filter-actions">
          <button type="button" data-select="all" aria-label="Select all releases and runs">All</button>
          <button type="button" data-select="none" aria-label="Clear all releases and runs">Clear</button>
        </div>
        <div class="filter-options"></div>
      </div>
    </div>
    <div class="resource-filter" id="lk-scenario-filter">
      <div id="lk-scenario-heading">Scenarios <span class="filter-count"></span></div>
      <button class="filter-trigger" type="button" popovertarget="lk-scenario-options" aria-expanded="false"
        aria-labelledby="lk-scenario-heading lk-scenario-selection">
        <span class="filter-selection" id="lk-scenario-selection"></span>
      </button>
      <div class="filter-popup" id="lk-scenario-options" popover aria-labelledby="lk-scenario-heading" role="group">
        <div class="filter-actions">
          <button type="button" data-select="all" aria-label="Select all scenarios">All</button>
          <button type="button" data-select="none" aria-label="Clear all scenarios">Clear</button>
        </div>
        <div class="filter-options"></div>
      </div>
    </div>
  </div>
  <div class="resource-key text-small" id="lk-resource-key" aria-label="Chart legend"></div>
  <div id="lk-resource-plots"></div>
  <details class="resource-data" hidden>
    <summary>Exact chart data</summary>
    <div class="table-responsive" id="lk-resource-table"></div>
  </details>
  `);
  const releasePicker = root.querySelector("#lk-resource-release");
  const releaseRows = groupBy(rows, row => row.build);
  const releaseNames = [...new Set(rows.map(row => row.build).reverse())];
  releasePicker.append(...releaseNames.map(name => new Option(name, name)));
  const metric = root.querySelector("#lk-resource-metric");
  const phaseGroup = root.querySelector("#lk-resource-phase");
  const phaseInputs = [...phaseGroup.querySelectorAll("input")];
  const meanLabels = [...root.querySelectorAll(".resource-mean-labels input")];
  const plots = root.querySelector("#lk-resource-plots");
  const table = root.querySelector("#lk-resource-table");
  const legend = root.querySelector("#lk-resource-key");
  const releaseFilter = root.querySelector("#lk-release-filter");
  const scenarioFilter = root.querySelector("#lk-scenario-filter");
  root.querySelector("#lk-resource-release-label").hidden = !releaseView;
  root.querySelector("#lk-resource-metric-label").hidden = releaseView;
  releaseFilter.hidden = releaseView;
  plots.classList.toggle("resource-release", releaseView);
  const fixtureNames = {
    dedicated: "5 nodes · dedicated control plane",
    colocated: "5 nodes · Pods on all nodes",
    roles: "Role-specific fixture",
    single: "1 node",
    binary: "Linux ARM64 file",
  };
  const meanShapes = [
    "M 4 0 A 4 4 0 1 1 -4 0 A 4 4 0 1 1 4 0 Z",
    "M -4 -4 H 4 V 4 H -4 Z",
    "M 0 -5 L 5 0 L 0 5 L -5 0 Z",
    "M 0 -5 L 5 4 H -5 Z",
    "M -5 -4 H 5 L 0 5 Z",
    "M -4 -5 L 5 0 L -4 5 Z",
    "M 4 -5 L -5 0 L 4 5 Z",
    "M -5 0 L -2.5 -4.5 H 2.5 L 5 0 L 2.5 4.5 H -2.5 Z",
    "M 0 -5 L 4.8 -1.5 L 3 4 H -3 L -4.8 -1.5 Z",
    "M 0 -5 L 1.5 -1.5 H 5 L 2.5 1 L 3.5 5 L 0 2.5 L -3.5 5 L -2.5 1 L -5 -1.5 H -1.5 Z",
    "M -1.5 -5 H 1.5 V -1.5 H 5 V 1.5 H 1.5 V 5 H -1.5 V 1.5 H -5 V -1.5 H -1.5 Z",
    "M -5 -3 L -3 -5 L 0 -2 L 3 -5 L 5 -3 L 2 0 L 5 3 L 3 5 L 0 2 L -3 5 L -5 3 L -2 0 Z",
    "M -5 -4 L 5 4 V -4 L -5 4 Z",
    "M -4 -5 H 4 L -4 5 H 4 Z",
    "M -5 -3 H 5 V 3 H -5 Z",
    "M -2.5 -5 H 2.5 V 5 H -2.5 Z",
  ];
  const runKey = row => JSON.stringify([row.build, row.fixture]);
  const styles = new Map();
  const styleCounts = { runtime: 0, binary: 0 };
  for (const row of rows) {
    const key = runKey(row);
    if (styles.has(key)) continue;
    const kind = row.metric === "size" ? "binary" : "runtime";
    const index = styleCounts[kind]++;
    styles.set(key, { index, hue: (index * 137.508 + 218) % 360 });
  }
  const number = (value, what) => value.toFixed(what === "cpu" && value < 1 ? 3 : 2);
  const meanLabelGap = 8;
  const svgNS = "http://www.w3.org/2000/svg";
  const hiddenRuns = new Set();
  const hiddenScenarios = new Set();
  const collapsedScenarios = new Set();
  let filterEntries = [];
  let charts = [];
  const tracker = new ResizeObserver(() => charts.forEach(drawChart));
  tracker.observe(plots);

  function statistics(values) {
    if (!values.length) return null;
    const sorted = [...values].sort((a, b) => a - b);
    const middle = Math.floor(sorted.length / 2);
    return {
      n: sorted.length,
      min: sorted[0],
      mean: sorted.reduce((sum, value) => sum + value / sorted.length, 0),
      median: sorted.length % 2 ? sorted[middle] : sorted[middle - 1] / 2 + sorted[middle] / 2,
      max: sorted[sorted.length - 1],
    };
  }

  function readBenchmarks(data) {
    if (!data?.labels || !Array.isArray(data.rows) || !data.rows.length) {
      throw new Error("Could not load measurements. Check that data.js is beside this page and contains valid benchmark data.");
    }
    const seen = new Set();
    const scenarios = ["shim", "worker", "follower", "leader", "cgroup", "single", "single-cgroup", "size"];
    const fixtures = ["dedicated", "colocated", "roles", "single", "binary"];
    const rows = data.rows.map((row, index) => {
      const valid = (condition, message) => {
        if (!condition) throw new Error(`Check data.js row ${index + 1}. ${message}`);
      };
      valid(row && typeof row.build === "string" && row.build.trim(), "A release name is required.");
      valid(fixtures.includes(row.fixture) && scenarios.includes(row.scenario) &&
            typeof data.labels[row.scenario] === "string", "The fixture and scenario must be recognized.");
      valid(["memory", "cpu", "size"].includes(row.metric), "The measure must be memory, cpu, or size.");
      valid((row.metric === "size") === (row.fixture === "binary") &&
            (row.metric === "size") === (row.scenario === "size"), "Binary sizes require the binary fixture and size scenario.");
      valid(Array.isArray(row.phases) && row.phases.length === 2 &&
            row.phases.every(phase => typeof phase === "string" && phase.trim()), "Two phase labels are required.");
      const identity = JSON.stringify([row.fixture, row.scenario, row.build, row.metric]);
      valid(!seen.has(identity), "Combine observations for the same fixture, scenario, release, and measure in one row.");
      seen.add(identity);
      if (row.metric === "size") {
        const isSize = value => Number.isSafeInteger(value) && value > 0;
        valid(Array.isArray(row.bytes) && row.bytes.length === 2 && isSize(row.bytes[0]) &&
              (row.bytes[1] === null || isSize(row.bytes[1])), "Provide a stripped byte count and an unstripped byte count or null.");
        const [first, second] = row.bytes.map(value => statistics(value === null ? [] : [value / 1024 ** 2]));
        return { ...row, first, second };
      }
      valid(Array.isArray(row.samples) && row.samples.length === 2 &&
            row.samples.every(values => Array.isArray(values) &&
              values.every(value => Number.isFinite(value) && value >= 0)) &&
            row.samples.some(values => values.length > 0), "Provide two arrays of finite, nonnegative measurements, including at least one observation.");
      const [first, second] = row.samples.map(statistics);
      return { ...row, first, second };
    });
    return { labels: data.labels, rows };
  }

  function el(tag, className, content) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (content !== undefined) node.textContent = content;
    return node;
  }

  function mark(svg, tag, attrs, content) {
    const node = document.createElementNS(svgNS, tag);
    for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
    if (content !== undefined) node.textContent = content;
    svg.append(node);
    return node;
  }

  function line(svg, x1, y1, x2, y2, color, stroke = 1) {
    return mark(svg, "line", { x1, y1, x2, y2, stroke: color, "stroke-width": stroke });
  }

  function gridLine(svg, x, top, bottom, value, decade) {
    const grid = line(svg, x, top, x, bottom, "var(--grid)");
    const halfDecades = value / (decade / 2);
    const nearest = Math.round(halfDecades);
    if (Math.abs(halfDecades - nearest) < 1e-8) {
      grid.classList.add(nearest % 2 === 0 ? "grid-decade" : "grid-five");
    }
  }

  function axis(max, width, margin, what) {
    const plotWidth = width - 2 * margin;
    const cpu = what === "cpu";
    const intervals = Math.max(1, Math.floor(plotWidth / 14));
    const raw = cpu ? Math.max(max, .02) / intervals : Math.max(1, max / intervals);
    const order = 10 ** Math.floor(Math.log10(raw));
    const step = [1, 2, 5, 10].find(n => n * order >= raw) * order;
    const count = Math.max(1, Math.ceil(max / step));
    return {
      scale: value => margin + plotWidth * (value / step) / count,
      ticks: Array.from({length: count + 1}, (_, i) => i * step),
      tickSpacing: plotWidth / count,
      decade: cpu ? 10 ** Math.floor(Math.log10(count * step)) : 10,
    };
  }

  function meanSymbol(svg, row, x, y, open, size = 1) {
    const { index, hue } = styles.get(runKey(row));
    svg.style.setProperty("--run-hue", hue);
    const attributes = {
      transform: `translate(${x} ${y}) scale(${size})`,
      fill: open ? "var(--surface)" : "var(--run-color)",
      stroke: "var(--run-color)",
      "stroke-width": 1.5,
      class: "resource-mean",
    };
    if (index < meanShapes.length) {
      return mark(svg, "path", { ...attributes, d: meanShapes[index] });
    }
    return mark(svg, "text", { ...attributes, stroke: "none",
      fill: "var(--run-color)", "text-anchor": "middle", "dominant-baseline": "central" }, index + 1);
  }

  function drawRow(svg, row, width, { scale, ticks, decade }, what, phases) {
    svg.replaceChildren();
    ticks.forEach(value => gridLine(svg, scale(value), 0, 50, value, decade));
    const baseline = 25;
    const meanMarks = [];
    let meansOverlap = false;
    let labelPositions = [row.first?.mean, row.second?.mean];
    if (phases.length === 2 && row.first && row.second) {
      line(svg, scale(row.first.median), baseline, scale(row.second.median), baseline, "var(--grid)", 1.4);
      meansOverlap = Math.abs(scale(row.first.mean) - scale(row.second.mean)) < 3;
      // Keep phase labels outside the pair even when the idle mean is higher.
      labelPositions = [Math.min(row.first.mean, row.second.mean), Math.max(row.first.mean, row.second.mean)];
    }
    for (const index of phases) {
      const item = observation(row, index);
      if (!item) {
        mark(svg, "text", { x: width - 3, y: index ? 46 : 11, "text-anchor": "end", class: "axis-label" },
             `${row.phases[index]} unrecorded`);
        continue;
      }
      const color = "var(--run-color)";
      mark(svg, "line", { x1: scale(item.min), y1: baseline, x2: scale(item.max), y2: baseline,
        stroke: color, "stroke-width": index ? 1.5 : 2.5, "stroke-dasharray": index ? "none" : "3 2" });
      for (const bound of [item.min, item.max]) {
        line(svg, scale(bound), baseline - 3, scale(bound), baseline + 3, color);
      }
      line(svg, scale(item.median), baseline - 5, scale(item.median), baseline + 5, color);
      const dot = meanSymbol(svg, row, scale(item.mean), baseline, index === 0, index && meansOverlap ? 0.62 : 1);
      meanMarks.push(dot);
      const details = `min ${number(item.min, what)}, mean ${number(item.mean, what)}, median ${number(item.median, what)}, max ${number(item.max, what)}, n=${item.n}`;
      mark(dot, "title", {}, `${row.phases[index]}, ${details}`);
      if (meanLabels[index].checked) {
        mark(svg, "text", {
          x: scale(labelPositions[index]) + (index ? meanLabelGap : -meanLabelGap),
          y: baseline, "dominant-baseline": "central",
          "text-anchor": index ? "start" : "end", class: "resource-value",
        }, number(item.mean, what));
      }
    }
    svg.append(...meanMarks);
  }

  function drawChart({ axis: svg, tracks, max, labelLength, what, phases }) {
    const width = svg.clientWidth;
    if (width < 34) return;
    const margin = Math.min(width / 3, labelLength * 7 + meanLabelGap + 2);
    const layout = axis(max, width, margin, what);
    const { scale, ticks, tickSpacing, decade } = layout;
    const tickLabels = ticks.map(value => Number(value.toPrecision(8)).toString());
    const labelSpacing = Math.max(...tickLabels.map(label => label.length)) * 7 + 8;
    const labelStride = Math.max(1, Math.ceil(labelSpacing / tickSpacing));
    svg.replaceChildren();
    line(svg, scale(ticks[0]), 21, scale(ticks[ticks.length - 1]), 21, "var(--grid)");
    ticks.forEach((value, index) => {
      const x = scale(value);
      gridLine(svg, x, 17, 21, value, decade);
      if (index % labelStride !== 0) return;
      const label = tickLabels[index];
      mark(svg, "text", { x: Math.min(width - label.length * 3.4, Math.max(label.length * 3.4, x)),
        y: 14, "text-anchor": "middle", class: "axis-label" }, label);
    });
    for (const [track, row] of tracks) drawRow(track, row, width, layout, what, phases);
  }

  function header(scenario, what) {
    return scenario === "cgroup" ? (what === "memory" ? "Service cgroup memory" : "Service cgroup CPU")
      : labels[scenario];
  }

  function fixtureTag(row) {
    if (row.fixture === "roles") {
      if (row.scenario === "shim") return "1 node · 1 and 8 shims";
      if (row.scenario === "worker") return "2 nodes · server + worker";
      return "3 nodes · control plane runs Pods";
    }
    return fixtureNames[row.fixture];
  }

  function observation(row, index) {
    return index === 0 ? row.first : row.second;
  }

  function sampleSize(row, phases) {
    if (phases.length === 1) return `(n=${observation(row, phases[0]).n})`;
    const first = row.first?.n;
    const second = row.second?.n;
    if (first === second || row.metric === "size") return `(n=${first})`;
    const sizes = [first, second].flatMap((n, i) => n ? [`${row.phases[i]} n=${n}`] : []);
    return `(${sizes.join(", ")})`;
  }

  function runLabel(row, phases, heading = row.build) {
    const label = el("div", "resource-build");
    label.append(el("span", "", `${heading} ${sampleSize(row, phases)}`));
    if (row.scenario !== "single") label.append(el("span", "fixture-tag", fixtureTag(row)));
    return label;
  }

  function axisLabel(what) {
    if (what === "cpu") return "CPU (% of one core)";
    return what === "size" ? "Binary size (MiB)" : "Memory (MiB)";
  }

  function renderTable(groups, what, phases) {
    const dataTable = el("table", "table table-sm");
    const head = el("thead");
    const heading = el("tr");
    const columns = what === "size" ? ["Release and fixture", "Stripped bytes", "Symbols-retained bytes"]
      : ["Release and fixture", "Phase", "N", "Min", "Mean", "Median", "Max"];
    columns.forEach((column, index) => {
      const cell = el("th", index > (what === "size" ? 0 : 1) ? "text-end" : "", column);
      cell.scope = "col";
      heading.append(cell);
    });
    head.append(heading);
    dataTable.append(head);
    for (const [scenario, items] of groups) {
      const body = el("tbody");
      const section = el("tr");
      const name = el("th", "", header(scenario, what));
      name.colSpan = columns.length;
      name.scope = "rowgroup";
      section.append(name);
      body.append(section);
      for (const row of items) {
        const release = () => {
          const cell = el("th");
          cell.scope = "row";
          cell.append(runLabel(row, phases));
          return cell;
        };
        if (what === "size") {
          const entry = el("tr");
          entry.append(release(), ...row.bytes.map(value =>
            el("td", "text-end tabular-nums", value === null ? "Unrecorded" : value.toLocaleString("en-US"))));
          body.append(entry);
          continue;
        }
        for (const i of phases) {
          const item = observation(row, i);
          const entry = el("tr");
          entry.append(release(), el("td", "", row.phases[i]));
          if (item) {
            const values = [item.n.toString(), ...["min", "mean", "median", "max"].map(key => number(item[key], what))];
            entry.append(...values.map(value => el("td", "text-end tabular-nums", value)));
          } else {
            const missing = el("td", "text-muted", "Unrecorded");
            missing.colSpan = 5;
            entry.append(missing);
          }
          body.append(entry);
        }
      }
      dataTable.append(body);
    }
    return dataTable;
  }

  function groupBy(items, keyOf) {
    const groups = new Map();
    for (const item of items) {
      const key = keyOf(item);
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(item);
    }
    return groups;
  }

  function measureData(what, selected, activePhases) {
    const phases = what === "size" ? [0, 1] : activePhases;
    const items = [];
    let max = 0;
    let labelLength = 0;
    for (const row of selected) {
      if (row.metric !== what) continue;
      const observations = phases.map(i => observation(row, i)).filter(Boolean);
      if (!observations.length) continue;
      items.push(row);
      for (const item of observations) {
        max = Math.max(max, item.max);
        labelLength = Math.max(labelLength, number(item.mean, what).length);
      }
    }
    return { what, phases, items, max, labelLength };
  }

  function disclosure(title, key, collapsed) {
    const section = el("details", "resource-section");
    section.open = !collapsed.has(key);
    const heading = el("summary", "resource-scenario");
    heading.append(el("h2", "", title));
    section.append(heading);
    section.addEventListener("toggle", () => {
      const isCollapsed = !section.open;
      if (!section.isConnected || isCollapsed === collapsed.has(key)) return;
      if (isCollapsed) collapsed.add(key);
      else collapsed.delete(key);
      saveView();
    });
    return section;
  }

  function createChart({ what, phases, max, labelLength }) {
    const figure = el("figure", "resource-chart");
    figure.setAttribute("aria-label", axisLabel(what));
    const svg = document.createElementNS(svgNS, "svg");
    svg.setAttribute("class", "resource-track resource-axis");
    svg.setAttribute("height", "22");
    svg.setAttribute("aria-hidden", "true");
    figure.append(el("figcaption", "resource-axis-caption", axisLabel(what)), svg);
    const tracks = [];
    charts.push({ axis: svg, tracks, max, labelLength, what, phases });
    return { figure, tracks };
  }

  function addTracks(container, tracks, items, phases, labelFor) {
    for (const row of items) {
      const track = document.createElementNS(svgNS, "svg");
      track.setAttribute("class", "resource-track resource-sample");
      track.setAttribute("height", "50");
      track.setAttribute("role", "img");
      const points = phases.map(i => {
        const item = observation(row, i);
        return item ? `${row.phases[i]} mean ${number(item.mean, row.metric)}, n=${item.n}` : `${row.phases[i]} unrecorded`;
      });
      track.setAttribute("aria-label", points.join(", "));
      container.append(runLabel(row, phases, labelFor(row)), track);
      tracks.push([track, row]);
    }
  }

  function plotScenarios(measure) {
    const { figure, tracks } = createChart(measure);
    for (const [scenario, items] of groupBy(measure.items, row => row.scenario)) {
      const section = disclosure(header(scenario, measure.what), scenario, collapsedScenarios);
      const sectionRows = el("div", "resource-rows");
      section.append(sectionRows);
      figure.append(section);
      addTracks(sectionRows, tracks, items, measure.phases, row => row.build);
    }
    plots.append(figure);
  }

  function plotRelease(measures) {
    for (const measure of measures) {
      const { figure, tracks } = createChart(measure);
      const byFixture = [...groupBy(measure.items, row => row.fixture).values()].flat();
      addTracks(figure, tracks, byFixture, measure.phases, row => header(row.scenario, measure.what));
      plots.append(figure);
    }
  }

  function availableRows() {
    return releaseView ? releaseRows.get(releasePicker.value) : rows.filter(row => row.metric === metric.value);
  }

  function render() {
    const what = metric.value;
    const measureNames = releaseView ? ["memory", "cpu", "size"] : [what];
    const available = availableRows();
    const showRuntime = releaseView ? available.some(row => row.metric !== "size") : what !== "size";
    phaseGroup.hidden = !showRuntime;
    const phaseLabels = showRuntime ? ["Idle", "Peak"] : ["Stripped", "Unstripped · symbols retained"];
    meanLabels.forEach((input, index) => {
      input.nextElementSibling.textContent = phaseLabels[index].split(" · ")[0];
    });

    const selected = available.filter(row => !hiddenScenarios.has(row.scenario) &&
      (releaseView || !hiddenRuns.has(runKey(row))));
    const activePhases = showRuntime ? phaseInputs.flatMap((input, i) => input.checked ? [i] : []) : [0, 1];
    const measures = measureNames.map(name => measureData(name, selected, activePhases));
    legend.replaceChildren(...activePhases.map(index =>
      el("span", "", `${index ? "◆" : "◇"} ${phaseLabels[index]}`)));
    if (showRuntime && activePhases.length) legend.append(el("span", "", "Whiskers show min–max"),
      el("span", "", activePhases.some(index => meanLabels[index].checked) ?
        "Symbols and labels show means" : "Symbols show means"),
      el("span", "", "Ticks show medians"));
    if (showRuntime && selected.some(row => row.metric === "size")) {
      legend.append(el("span", "", "Binary size · ◇ stripped / ◆ unstripped"));
    }

    charts = [];
    plots.replaceChildren();
    const populated = measures.filter(measure => measure.items.length);
    table.closest("details").hidden = !populated.length;
    if (!populated.length) {
      const emptySelection = releaseView ? "Select scenarios to show measurements." :
        "Select releases and scenarios to show measurements.";
      let message = emptySelection;
      if (selected.length) {
        message = activePhases.length ? "The selected phase has no recorded measurements." :
          "Select Idle or Peak to show measurements.";
      }
      plots.append(el("p", "resource-empty", message));
      table.replaceChildren();
      return;
    }

    if (releaseView) plotRelease(populated);
    else plotScenarios(populated[0]);
    charts.forEach(drawChart);
    table.replaceChildren(...populated.flatMap(({ what, phases, items }) => {
      const exact = renderTable(groupBy(items, row => row.scenario), what, phases);
      return releaseView ? [el("h3", "resource-table-measure", axisLabel(what)), exact] : [exact];
    }));
  }

  function checkbox(label, ids, hidden, row) {
    const wrapper = el("label", "filter-choice");
    const input = el("input");
    input.type = "checkbox";
    const text = el("span", "filter-label", label);
    if (row) {
      const symbol = document.createElementNS(svgNS, "svg");
      symbol.setAttribute("class", "filter-symbol");
      symbol.setAttribute("width", "13");
      symbol.setAttribute("height", "13");
      symbol.setAttribute("aria-hidden", "true");
      meanSymbol(symbol, row, 6.5, 6.5, false);
      text.prepend(symbol);
    }
    wrapper.append(input, text);
    input.addEventListener("change", () => setVisibility(ids, hidden, input.checked));
    filterEntries.push({ input, ids, hidden });
    return wrapper;
  }

  function setVisibility(ids, hidden, visible) {
    for (const id of ids) {
      if (visible) hidden.delete(id);
      else hidden.add(id);
    }
    saveView();
    refreshFilters();
    render();
  }

  function refreshFilters() {
    for (const { input, ids, hidden } of filterEntries) {
      const count = ids.filter(id => !hidden.has(id)).length;
      input.checked = count === ids.length;
      input.indeterminate = count > 0 && count < ids.length;
    }
    const { runs, releases, scenarios } = filterOptions();
    if (!releaseView) {
      const selectedReleases = [...releases].flatMap(([build, ids]) => {
        const selected = ids.filter(id => !hiddenRuns.has(id));
        return selected.length === ids.length ? [build] :
          selected.map(id => `${build} (${fixtureNames[runs.get(id).fixture]})`);
      });
      showSelection(releaseFilter, selectedReleases, "Select releases and runs");
      const selectedRuns = [...runs.keys()].filter(id => !hiddenRuns.has(id)).length;
      releaseFilter.querySelector(".filter-count").textContent = `(${selectedRuns}/${runs.size})`;
    }
    const selectedScenarios = scenarios.filter(id => !hiddenScenarios.has(id));
    showSelection(scenarioFilter, selectedScenarios.map(scenarioFilterLabel), "Select scenarios");
    scenarioFilter.querySelector(".filter-count").textContent = `(${selectedScenarios.length}/${scenarios.length})`;
  }

  function showSelection(filter, names, placeholder) {
    const value = names.length ? names.join(", ") : placeholder;
    const trigger = filter.querySelector(".filter-trigger");
    trigger.title = value;
    trigger.querySelector(".filter-selection").textContent = value;
  }

  function filterGroups() {
    const { runs, scenarios } = filterOptions();
    const groups = [[scenarioFilter, hiddenScenarios, scenarios]];
    if (!releaseView) groups.push([releaseFilter, hiddenRuns, [...runs.keys()]]);
    return groups;
  }

  function filterOptions() {
    const available = availableRows();
    const runs = new Map(available.map(row => [runKey(row), row]));
    const releases = new Map();
    for (const [key, row] of runs) {
      if (!releases.has(row.build)) releases.set(row.build, []);
      releases.get(row.build).push(key);
    }
    return { runs, releases, scenarios: [...new Set(available.map(row => row.scenario))] };
  }

  function scenarioFilterLabel(scenario) {
    return releaseView ? labels[scenario] : header(scenario, metric.value);
  }

  function buildFilters() {
    filterEntries = [];
    const { runs, releases, scenarios } = filterOptions();
    const releaseOptions = releaseFilter.querySelector(".filter-options");
    releaseOptions.replaceChildren();
    if (!releaseView) {
      for (const [build, ids] of releases) {
        const group = el("div", "filter-release");
        const row = runs.get(ids[0]);
        const selection = checkbox(build, ids, hiddenRuns, ids.length === 1 ? row : undefined);
        group.append(selection);
        if (ids.length === 1) {
          selection.append(el("span", "fixture-tag", fixtureNames[row.fixture]));
        } else {
          for (const id of ids) {
            const run = runs.get(id);
            group.append(checkbox(fixtureNames[run.fixture], [id], hiddenRuns, run));
          }
        }
        releaseOptions.append(group);
      }
    }
    const scenarioOptions = scenarioFilter.querySelector(".filter-options");
    scenarioOptions.replaceChildren(...scenarios.map(scenario =>
      checkbox(scenarioFilterLabel(scenario), [scenario], hiddenScenarios)));
    refreshFilters();
  }

  function restoreView() {
    updateViewLink();
    const view = new URLSearchParams(location.hash.slice(1));
    for (const control of [releasePicker, metric]) {
      const selected = view.get(control.name);
      control.value = [...control.options].some(option => option.value === selected) ? selected : control.options[0].value;
    }
    const savedPhase = view.get("phase");
    const phase = ["idle", "peak", "none"].includes(savedPhase) ? savedPhase : "both";
    for (const input of phaseInputs) input.checked = phase === "both" || phase === input.value;
    const hiddenLabels = view.getAll("hideLabel");
    for (const input of meanLabels) input.checked = !hiddenLabels.includes(input.value);
    for (const [key, selection] of [["hideRun", hiddenRuns], ["hideScenario", hiddenScenarios],
      ["collapsedScenario", collapsedScenarios]]) {
      selection.clear();
      for (const id of view.getAll(key)) selection.add(id);
    }
    buildFilters();
    render();
  }

  function saveView() {
    const phases = phaseInputs.filter(input => input.checked).map(input => input.value);
    const phase = phases.length === 2 ? "both" : phases[0] ?? "none";
    const view = new URLSearchParams({ measure: metric.value, phase });
    if (releasePicker.selectedIndex > 0) view.set(releasePicker.name, releasePicker.value);
    for (const input of meanLabels) {
      if (!input.checked) view.append("hideLabel", input.value);
    }
    for (const [key, selection] of [["hideRun", hiddenRuns], ["hideScenario", hiddenScenarios],
      ["collapsedScenario", collapsedScenarios]]) {
      for (const id of selection) view.append(key, id);
    }
    history.replaceState(null, "", "#" + view);
    updateViewLink();
  }

  function updateViewLink() {
    viewTarget.hash = location.hash;
    viewLink.href = viewTarget.href;
  }

  function placeFilterPopup(trigger, popup) {
    const anchor = trigger.getBoundingClientRect();
    const inset = 8;
    const gap = 5;
    const viewportWidth = document.documentElement.clientWidth;
    const above = anchor.top - inset - gap;
    const below = window.innerHeight - anchor.bottom - inset - gap;
    const openAbove = below < 240 && above > below;
    const width = Math.min(Math.max(anchor.width, 260), viewportWidth - 2 * inset);
    popup.style.width = `${width}px`;
    popup.style.left = `${Math.max(inset, Math.min(anchor.left, viewportWidth - width - inset))}px`;
    popup.style.top = openAbove ? "auto" : `${anchor.bottom + gap}px`;
    popup.style.bottom = openAbove ? `${window.innerHeight - anchor.top + gap}px` : "auto";
    popup.style.maxHeight = `${Math.min(360, Math.max(0, openAbove ? above : below))}px`;
  }

  for (const [filter] of filterGroups()) {
    const trigger = filter.querySelector(".filter-trigger");
    const popup = filter.querySelector(".filter-popup");
    popup.addEventListener("beforetoggle", event => {
      if (event.newState === "open") placeFilterPopup(trigger, popup);
    });
    popup.addEventListener("toggle", event => {
      trigger.setAttribute("aria-expanded", String(event.newState === "open"));
    });
    const reposition = () => {
      if (!popup.matches(":popover-open")) return;
      const anchor = trigger.getBoundingClientRect();
      if (anchor.bottom <= 0 || anchor.top >= window.innerHeight) popup.hidePopover();
      else placeFilterPopup(trigger, popup);
    };
    window.addEventListener("resize", reposition);
    window.addEventListener("scroll", reposition);
    filter.querySelector(".filter-actions").addEventListener("click", event => {
      if (!event.target.dataset.select) return;
      const [, hidden, ids] = filterGroups().find(([panel]) => panel === filter);
      setVisibility(ids, hidden, event.target.dataset.select === "all");
    });
  }
  for (const control of [releasePicker, metric]) {
    control.addEventListener("change", () => {
      saveView();
      buildFilters();
      render();
    });
  }
  for (const input of [...phaseInputs, ...meanLabels]) {
    input.addEventListener("change", () => {
      saveView();
      render();
    });
  }
  window.addEventListener("hashchange", restoreView);
  status.hidden = true;
  root.querySelector(".resource-controls").hidden = false;
  restoreView();
})();
