// The buttons that copy an address. Without scripts they stay hidden, and the address is selected
// with one press.
const said = document.getElementById("said");
for (const button of document.querySelectorAll("button[data-address]")) {
    button.hidden = false;
    button.addEventListener("click", async () => {
        const address = button.dataset.address;
        try {
            await navigator.clipboard.writeText(address);
            said.textContent = `Copied ${address}`;
        } catch {
            said.textContent = `Could not copy. Select ${address} and copy it.`;
        }
    });
}
