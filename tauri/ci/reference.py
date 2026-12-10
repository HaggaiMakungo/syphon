"""reference.py out.png: render the page in Chromium at 800x540, the engine the mockups were designed in."""
import pathlib
import sys

from playwright.sync_api import sync_playwright

index = pathlib.Path(__file__).resolve().parent.parent / "src" / "index.html"
with sync_playwright() as p:
    browser = p.chromium.launch()
    page = browser.new_page(viewport={"width": 800, "height": 540}, device_scale_factor=1)
    page.add_init_script("window.__SYPHON_DEMO = true;")
    page.goto(index.as_uri())
    page.wait_for_timeout(2000)
    page.screenshot(path=sys.argv[1], omit_background=True)
    browser.close()
