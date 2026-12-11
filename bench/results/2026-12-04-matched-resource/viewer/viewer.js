(() => {
  const root = document.getElementById("litek8s-role-resources");
  const status = root.querySelector("#lk-resource-status");
  const datasets = window.litek8sBenchmarkDatasets;
  const verifiedView = root.dataset.dataset === "release";
  const releaseDataset = "2026-12-04-verified-release-resource";
  const dataRoot = verifiedView ? `../../${releaseDataset}/` : "../";
  const retestSources = [
    ["public", "2026-12-05-public-pgo", "public-pgo"],
    ["spec14", "2026-12-04-spec14-leader-pgo"],
    ["pre", "2026-12-04-earlier-pgo-retest/pre"],
    ["spec12", "2026-12-04-earlier-pgo-retest/spec12"],
    ["spec13", "2026-12-04-earlier-pgo-retest/spec13"],
  ];
  let data;
  try {
    const name = verifiedView ? releaseDataset : "2026-12-04-matched-resource";
    data = readBenchmarks(datasets?.[name], verifiedView ? retestSources : []);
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
  <dialog id="lk-benchmark-info" aria-labelledby="lk-info-title">
    <form method="dialog" class="resource-info-heading">
      <h2 id="lk-info-title">About these benchmarks</h2>
      <button autofocus>Close</button>
    </form>
    <h3>Fixtures and workload</h3>
    <p>The cluster has one voting Raft leader, two voting followers, and three workers. Every node hosts one resident
      crun Pod. The standalone server uses WAL storage and a local crun node.</p>
    <p>Each ARM64 Linux VM has 1 vCPU, 512 MiB RAM, an 8 GiB OS disk, and a dedicated 8 GiB data disk.
      The host is an Apple M4 Max running QEMU 11.1.1 with HVF. The guests use Ubuntu 24.04,
      Linux 6.8.0-147-generic, and crun 1.14.1.</p>
    <p>The target is five trials per build and topology. Each trial starts with fresh cluster state and the same preseeded
      BusyBox image. During the workload, the driver creates one Deployment replica per node and sends five HTTP
      requests per second to each resident Pod. The Spec 14 HPA check ran separately.</p>
    <h3>Measurements</h3>
    <p>Process memory uses PSS. The cgroup scenarios use the litek8s service's cgroup v2 memory and CPU counters.
      The crun-shim scenarios follow one resident shim per node. CPU is a percentage of one core.</p>
    <p>After a 15-second settle, idle memory is the median of the one-second samples in a 15-second window.
      Idle CPU uses the full window's counter change. Peak memory and CPU use the highest sampled memory
      and one-second CPU rate during the 24-second workload. The MemAvailable load value is the minimum
      available guest memory during that window. Deployment readiness is the elapsed time until all load replicas are Ready.</p>
    <h3>Reading the charts</h3>
    <p>Whiskers mark the minimum and maximum, ticks mark the median, and symbols mark the mean.
      The sample count <var>n</var> is the number of observations per phase. Each measured node contributes
      one idle and one peak observation per trial. In <strong>Exact chart data</strong>, expand a sample count
      to see its individual node and trial values.</p>
    <h3>Executable sizes</h3>
    <p>Public v0.2.26 uses the upstream ARM64 binary as shipped. ${data.releases.some(build => build.key === "public-pgo")
      ? "Public PGO v0.2.26 uses the same source rebuilt with a benchmark-trained profile. " : ""}${data.verified
      ? "Each included fork executable has an approved native release build receipt." + (data.refreshed.length
        ? " Refreshed releases use the PGO retest measurements. The linked retest reports include the controls."
        : "")
      : "The fork rows use diagnostic static musl rebuilds. Their unstripped sizes include the retained debug information."}</p>
    <p><a href="${dataRoot}README.md">Full methodology</a> · <a href="${dataRoot}raw/fixture.json">Fixture details</a> ·
      <a href="data.js">Summary data</a> · <a href="${dataRoot}summary.csv">Summary CSV</a> ·
      <a href="../../2026-12-04-hpa-pgo-arm64/role-charts/viewer/index.html">Historical results</a></p>
  </dialog>
  <div class="resource-controls" hidden>
    <label class="form-label" id="lk-resource-release-label" hidden>Release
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
      <div id="lk-release-heading">Releases <span class="filter-count"></span></div>
      <button class="filter-trigger" type="button" popovertarget="lk-release-options" aria-expanded="false"
        aria-labelledby="lk-release-heading lk-release-selection">
        <span class="filter-selection" id="lk-release-selection"></span>
      </button>
      <div class="filter-popup" id="lk-release-options" popover aria-labelledby="lk-release-heading" role="group">
        <div class="filter-actions">
          <button type="button" data-select="all" aria-label="Select all releases">All</button>
          <button type="button" data-select="none" aria-label="Clear all releases">Clear</button>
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
  const info = root.querySelector("#lk-benchmark-info");
  root.querySelector(".resource-info-button").addEventListener("click", () => info.showModal());
  const releasePicker = root.querySelector("#lk-resource-release");
  const releaseRows = groupBy(rows, row => row.build);
  const releaseNames = [data.defaultRelease, ...data.releases.map(build => build.label)
    .filter(label => label !== data.defaultRelease)];
  releasePicker.append(...releaseNames.map(name => new Option(buildLabel(name), name)));
  const metric = root.querySelector("#lk-resource-metric");
  if (data.verified) metric.add(new Option("Deployment readiness", "readiness"));
  const phaseGroup = root.querySelector("#lk-resource-phase");
  const phaseInputs = [...phaseGroup.querySelectorAll("input")];
  const meanLabels = [...root.querySelectorAll(".resource-mean-labels input")];
  const plots = root.querySelector("#lk-resource-plots");
  const table = root.querySelector("#lk-resource-table");
  const legend = root.querySelector("#lk-resource-key");
  const receipt = el("p", "text-small");
  if (data.verified && releaseView) status.after(receipt);
  const releaseFilter = root.querySelector("#lk-release-filter");
  const scenarioFilter = root.querySelector("#lk-scenario-filter");
  root.querySelector("#lk-resource-release-label").hidden = !releaseView;
  root.querySelector("#lk-resource-metric-label").hidden = releaseView;
  releaseFilter.hidden = releaseView;
  plots.classList.toggle("resource-release", releaseView);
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
  const hiddenReleases = new Set();
  const hiddenScenarios = new Set();
  const collapsedScenarios = new Set();
  let filterEntries = [];
  let charts = [];
  const tracker = new ResizeObserver(() => charts.forEach(drawChart));
  tracker.observe(plots);

  function readBenchmarks(data, retestSources) {
    if (!data?.labels || !Array.isArray(data.summary) || !data.summary.length) {
      throw new Error("Could not load the generated benchmark summary.");
    }
    let { releases, summary } = data;
    const refreshed = [];
    if (data.verified && retestSources.length) {
      const series = groupBy(summary, entry => entry.build);
      releases = [...releases];
      const phaseKey = ({ fixture, scenario, metric, phase }) => JSON.stringify([fixture, scenario, metric, phase]);
      const baseline = new Map(summary.filter(entry => entry.build === data.defaultRelease && entry.n)
        .map(entry => [phaseKey(entry), entry.median]));
      for (const [key, name, additional] of retestSources) {
        const retest = datasets[name];
        if (additional && (!retest || retest.completed_trials !== retest.planned_trials)) continue;
        const original = releases.find(build => build.key === key);
        const build = retest?.releases.find(item => item.key === (additional ?? `${key}-refresh`) && item.approved);
        if (!retest?.verified || !original || !build || build.revision !== original.revision) {
          throw new Error(`Could not verify the PGO retest for ${key}.`);
        }
        if (additional && (retest.releases.find(item => item.key === key)?.binary_sha256 !== original.binary_sha256 ||
            build.binary_sha256 === original.binary_sha256)) {
          throw new Error(`The PGO comparison for ${key} has inconsistent executable identities.`);
        }
        if (retest.completed_trials !== retest.planned_trials ||
            build.completed.single !== 5 || build.completed.six !== 5) continue;
        const reportRoot = `../../${name}/`;
        const label = additional ? build.label : original.label;
        const release = { ...build, label, reportRoot };
        series.set(label, retest.summary.filter(entry => entry.build === build.label).map(entry => {
          const reference = baseline.get(phaseKey(entry));
          return { ...entry, build: label, reportRoot,
            delta_public: entry.n && reference !== undefined ? entry.median - reference : null };
        }));
        const position = releases.indexOf(original);
        if (additional) {
          releases.splice(position + 1, 0, release);
        } else {
          releases[position] = release;
          refreshed.push(label);
        }
      }
      summary = releases.flatMap(build => series.get(build.label));
    }
    const rows = new Map();
    for (const entry of summary) {
      const { build, fixture, scenario, metric, phase, accounting, bytes } = entry;
      const key = JSON.stringify([build, fixture, scenario, metric]);
      const size = metric === "size";
      const index = (size ? phase !== "stripped" : phase === "peak") ? 1 : 0;
      if (!rows.has(key)) {
        rows.set(key, { build, fixture, scenario, metric, accounting,
          phases: size ? ["Stripped", "Unstripped"] : ["Idle", "Peak"],
          first: null, second: null, bytes: [null, null] });
      }
      const row = rows.get(key);
      row[index ? "second" : "first"] = entry.n ? entry : null;
      if (size) row.bytes[index] = bytes;
    }
    return { ...data, releases, refreshed, rows: [...rows.values()] };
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
    const fractional = what === "cpu" || what === "readiness";
    const intervals = Math.max(1, Math.floor(plotWidth / 14));
    const raw = fractional ? Math.max(max, .02) / intervals : Math.max(1, max / intervals);
    const order = 10 ** Math.floor(Math.log10(raw));
    const step = [1, 2, 5, 10].find(n => n * order >= raw) * order;
    const count = Math.max(1, Math.ceil(max / step));
    return {
      scale: value => margin + plotWidth * (value / step) / count,
      ticks: Array.from({length: count + 1}, (_, i) => i * step),
      tickSpacing: plotWidth / count,
      decade: fractional ? 10 ** Math.floor(Math.log10(count * step)) : 10,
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

  function observation(row, index) {
    return index === 0 ? row.first : row.second;
  }

  function sampleSize(row, phases) {
    const counts = phases.map(i => observation(row, i)?.n ?? 0);
    if (counts.every(n => n === counts[0])) return `(n=${counts[0]})`;
    return `(${counts.map((n, i) => `${row.phases[phases[i]]} n=${n}`).join(", ")})`;
  }

  function buildLabel(name) {
    return !data.verified && name !== "Public v0.2.26" && data.releases.some(build => build.label === name)
      ? `${name} (diagnostic rebuild)` : name;
  }

  function runLabel(row, phases, heading = row.build) {
    const label = el("div", "resource-build");
    label.append(el("span", "", `${buildLabel(heading)} ${sampleSize(row, phases)}`));
    return label;
  }

  function axisLabel(what) {
    if (what === "cpu") return "CPU (% of one core)";
    if (what === "readiness") return "Deployment readiness (seconds)";
    return what === "size" ? "Binary size (MiB)" : "Memory (MiB)";
  }

  function observationList(item) {
    const cell = el("td", "text-end tabular-nums");
    const details = el("details", "resource-observations");
    details.append(el("summary", "", String(item.n)));
    const list = el("ul");
    const reportRoot = item.reportRoot ?? dataRoot;
    for (const sample of item.observations) {
      const li = el("li");
      const link = el("a", "", `Trial ${sample.round} · ${sample.node} · ${sample.role}`);
      link.href = reportRoot + sample.raw;
      li.append(link, document.createTextNode(` · ${sample.value ?? "Unrecorded"}`));
      if (sample.trial) {
        const receiptLink = el("a", "", "Trial identity");
        receiptLink.href = reportRoot + sample.trial;
        li.append(document.createTextNode(" · "), receiptLink,
          document.createTextNode(` · executable SHA-256 ${sample.binary_sha256}`));
      }
      list.append(li);
    }
    details.append(list);
    cell.append(details);
    return cell;
  }

  function renderTable(groups, what, phases) {
    const dataTable = el("table", "table table-sm");
    const head = el("thead");
    const heading = el("tr");
    const columns = what === "size" ? ["Release", "Stripped executable", "Unstripped executable"]
      : ["Release", "Phase", "N", "Min", "Mean", "Median", "Max"];
    const showDelta = data.verified && what !== "size";
    if (showDelta) columns.push("Median Δ vs shipped Public");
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
      const name = el("th", "", labels[scenario]);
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
            el("td", "text-end tabular-nums", value === null ? "Unrecorded" :
              `${value.toLocaleString("en-US")} bytes · ${(value / 1024 ** 2).toFixed(6)} MiB`)));
          body.append(entry);
          continue;
        }
        for (const i of phases) {
          const item = observation(row, i);
          const entry = el("tr");
          entry.append(release(), el("td", "", row.phases[i]));
          if (item) {
            const values = ["min", "mean", "median", "max"].map(key => String(item[key]));
            entry.append(observationList(item), ...values.map(value => el("td", "text-end tabular-nums", value)));
            if (showDelta) {
              const delta = item.delta_public;
              entry.append(el("td", "text-end tabular-nums", delta == null ? "—" :
                `${delta >= 0 ? "+" : "−"}${number(Math.abs(delta), what)}`));
            }
          } else {
            const missing = el("td", "text-muted", "Unrecorded");
            missing.colSpan = showDelta ? 6 : 5;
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
      if (!phases.length) continue;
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
      const section = disclosure(labels[scenario], scenario, collapsedScenarios);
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
      addTracks(figure, tracks, byFixture, measure.phases, row => labels[row.scenario]);
      plots.append(figure);
    }
  }

  function availableRows() {
    return releaseView ? releaseRows.get(releasePicker.value) : rows.filter(row => row.metric === metric.value);
  }

  function render() {
    const what = metric.value;
    if (releaseView) {
      const selectedRelease = data.releases.find(build => build.label === releasePicker.value);
      const { single, six } = selectedRelease.completed;
      const prefix = data.refreshed.includes(selectedRelease.label) ? "Refreshed PGO · " : "";
      status.textContent = `${prefix}${single}/5 single-node trials · ${six}/5 six-node trials completed.`;
      if (data.verified) {
        receipt.replaceChildren();
        if (selectedRelease.approved) {
          const link = el("a", "", "Build receipt");
          link.href = `${selectedRelease.reportRoot ?? dataRoot}raw/build/${selectedRelease.key}/provenance.json`;
          receipt.append(link, document.createTextNode(` · ${selectedRelease.binary_sha256}`));
        } else {
          receipt.textContent = "Executable qualification pending.";
        }
      }
    }
    const measureNames = releaseView ? ["memory", "cpu", "readiness", "size"] : [what];
    const available = availableRows();
    const showRuntime = releaseView ? available.some(row => row.metric !== "size") : what !== "size";
    phaseGroup.hidden = !showRuntime;
    const phaseLabels = showRuntime ? ["Idle", "Peak"] : ["Stripped", "Unstripped"];
    meanLabels.forEach((input, index) => {
      input.nextElementSibling.textContent = phaseLabels[index].split(" · ")[0];
    });

    const selected = available.filter(row => !hiddenScenarios.has(row.scenario) &&
      (releaseView || !hiddenReleases.has(row.build)));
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

  function checkbox(label, id, hidden) {
    const wrapper = el("label", "filter-choice");
    const input = el("input");
    input.type = "checkbox";
    wrapper.append(input, el("span", "filter-label", label));
    input.addEventListener("change", () => setVisibility([id], hidden, input.checked));
    filterEntries.push({ input, id, hidden });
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
    for (const { input, id, hidden } of filterEntries) {
      input.checked = !hidden.has(id);
    }
    const { releases, scenarios } = filterOptions();
    if (!releaseView) {
      const selectedReleases = releases.filter(name => !hiddenReleases.has(name));
      showSelection(releaseFilter, selectedReleases, "Select releases");
      releaseFilter.querySelector(".filter-count").textContent = `(${selectedReleases.length}/${releases.length})`;
    }
    const selectedScenarios = scenarios.filter(id => !hiddenScenarios.has(id));
    showSelection(scenarioFilter, selectedScenarios.map(id => labels[id]), "Select scenarios");
    scenarioFilter.querySelector(".filter-count").textContent = `(${selectedScenarios.length}/${scenarios.length})`;
  }

  function showSelection(filter, names, placeholder) {
    const value = names.length ? names.join(", ") : placeholder;
    const trigger = filter.querySelector(".filter-trigger");
    trigger.title = value;
    trigger.querySelector(".filter-selection").textContent = value;
  }

  function filterGroups() {
    const { releases, scenarios } = filterOptions();
    const groups = [[scenarioFilter, hiddenScenarios, scenarios]];
    if (!releaseView) groups.push([releaseFilter, hiddenReleases, releases]);
    return groups;
  }

  function filterOptions() {
    return {
      releases: data.releases.map(build => build.label),
      scenarios: [...new Set(availableRows().map(row => row.scenario))],
    };
  }

  function buildFilters() {
    filterEntries = [];
    const { releases, scenarios } = filterOptions();
    const releaseOptions = releaseFilter.querySelector(".filter-options");
    if (!releaseView) {
      releaseOptions.replaceChildren(...releases.map(name => checkbox(name, name, hiddenReleases)));
    }
    const scenarioOptions = scenarioFilter.querySelector(".filter-options");
    scenarioOptions.replaceChildren(...scenarios.map(scenario =>
      checkbox(labels[scenario], scenario, hiddenScenarios)));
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
    for (const [key, selection] of [["hideRelease", hiddenReleases], ["hideScenario", hiddenScenarios],
      ["collapsedScenario", collapsedScenarios]]) {
      selection.clear();
      for (const id of view.getAll(key)) selection.add(id);
    }
    const legacyRuns = new Set(view.getAll("hideRun"));
    if (!releaseView && legacyRuns.size) {
      for (const [name, available] of groupBy(availableRows(), row => row.build)) {
        if (available.every(row => legacyRuns.has(runKey(row)))) hiddenReleases.add(name);
      }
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
    for (const [key, selection] of [["hideRelease", hiddenReleases], ["hideScenario", hiddenScenarios],
      ["collapsedScenario", collapsedScenarios]]) {
      for (const id of selection) view.append(key, id);
    }
    if (location.protocol === "file:") location.hash = String(view);
    else history.replaceState(null, "", "#" + view);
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
  status.textContent = data.refreshed.length
    ? `${data.completed_trials} of ${data.planned_trials} original release trials completed. Refreshed PGO measurements for ${data.refreshed.join(", ")}.`
    : `${data.completed_trials} of ${data.planned_trials} trials completed.`;
  root.querySelector(".resource-controls").hidden = false;
  restoreView();
})();
