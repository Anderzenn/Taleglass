// Fades sections in as they scroll into view, and adds a button back to the top.
(function () {
  var calm = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  var top = document.createElement("button");
  top.className = "to-top";
  top.type = "button";
  top.setAttribute("aria-label", "Back to top");
  top.innerHTML = '<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18 15l-6-6-6 6"/></svg>';
  top.addEventListener("click", function () {
    window.scrollTo({ top: 0, behavior: calm ? "auto" : "smooth" });
  });
  document.body.appendChild(top);
  var ticking = false;
  function onScroll() {
    if (ticking) return;
    ticking = true;
    requestAnimationFrame(function () {
      top.classList.toggle("shown", window.scrollY > 600);
      ticking = false;
    });
  }
  window.addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  if (calm || !("IntersectionObserver" in window)) return;
  var items = document.querySelectorAll(".section-head, .grid > .card, .split > *, .gallery figure, .faq details, .narrow > h2, .narrow > p, .card.scans");
  var seen = new IntersectionObserver(function (entries) {
    entries.forEach(function (e) {
      if (!e.isIntersecting) return;
      e.target.classList.add("in");
      seen.unobserve(e.target);
    });
  }, { rootMargin: "0px 0px -8% 0px" });
  items.forEach(function (el, i) {
    // Anything already on screen stays put; the rest fades in.
    if (el.getBoundingClientRect().top < window.innerHeight) return;
    el.classList.add("reveal");
    el.style.transitionDelay = (i % 3) * 60 + "ms";
    seen.observe(el);
  });
})();
