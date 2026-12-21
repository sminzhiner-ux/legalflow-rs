copyPrompt(html);
const confirmation = ["confirmation", "denied"].includes(module.exports({}).status);
document.querySelector("pre").textContent = JSON.stringify({challenge: confirmation});
document.currentScript.remove();
