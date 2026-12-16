// Points the download buttons straight at the files of the newest release.
// Without this (or if GitHub can't be reached) they open the releases page instead.
(function () {
  var links = document.querySelectorAll("[data-asset]");
  var versions = document.querySelectorAll("[data-version]");
  var scans = document.querySelector("[data-scans]");
  if (!links.length && !versions.length && !scans) return;
  fetch("https://api.github.com/repos/Anderzenn/Taleglass/releases/latest", { headers: { Accept: "application/vnd.github+json" } })
    .then(function (r) { return r.ok ? r.json() : Promise.reject(r.status); })
    .then(function (rel) {
      var assets = rel.assets || [];
      links.forEach(function (a) {
        var end = a.getAttribute("data-asset");
        var hit = assets.find(function (x) { return x.name.slice(-end.length) === end; });
        if (!hit) return;
        a.href = hit.browser_download_url;
        var size = a.querySelector("small");
        if (size) size.textContent = (hit.size / 1048576).toFixed(0) + " MB";
      });
      versions.forEach(function (el) { el.textContent = rel.tag_name; });
      if (scans) showScans(rel.body || "");
    })
    .catch(function () {});

  // The release notes end with a list the release workflow writes, one line per file:
  // - [name](https://www.virustotal.com/gui/file/<sha256>): flagged by 0 of 66 engines
  function showScans(body) {
    var re = /^- \[(.+?)\]\((https:\/\/www\.virustotal\.com\/gui\/file\/[0-9a-f]{64})\)(?::\s*(.*))?$/gm;
    var rows = [], m;
    while ((m = re.exec(body))) rows.push(m);
    if (!rows.length) return;
    scans.textContent = "";
    rows.forEach(function (m) {
      var li = document.createElement("li");
      var name = document.createElement("span");
      name.textContent = m[1];
      var a = document.createElement("a");
      a.href = m[2];
      a.rel = "nofollow";
      var hit = /flagged by (\d+) of (\d+)/.exec(m[3] || "");
      if (hit) {
        a.textContent = hit[1] + " of " + hit[2] + " engines flagged it";
        a.className = hit[1] === "0" ? "clean" : "flagged";
        var who = /\((.+)\)\s*$/.exec(m[3]);
        if (who) a.title = who[1];
      } else {
        a.textContent = "See the result";
      }
      li.appendChild(name);
      li.appendChild(a);
      scans.appendChild(li);
    });
  }
})();
