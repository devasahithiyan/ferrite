const box = document.querySelector("input"), none = document.querySelector(".none");
box.addEventListener("input", () => {
  document.body.classList.add("filtering");
  const words = box.value.toLowerCase().split(/\s+/);
  let any = false;
  for (const section of document.querySelectorAll("section")) {
    let shown = false;
    for (const row of section.querySelectorAll("li")) {
      const text = (row.textContent + " " + row.firstChild.href).toLowerCase();
      row.hidden = !words.every(word => text.includes(word));
      shown ||= !row.hidden;
    }
    section.hidden = !shown;
    any ||= shown;
  }
  none.hidden = any;
});
