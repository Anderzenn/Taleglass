// Points the download buttons straight at the files of the newest release.
// Without this (or if GitHub can't be reached) they open the releases page instead.
(function () {
  var links = document.querySelectorAll("[data-asset]");
  var versions = document.querySelectorAll("[data-version]");
  if (!links.length && !versions.length) return;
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
    })
    .catch(function () {});
})();
