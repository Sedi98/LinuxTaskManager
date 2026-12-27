"""Opens a window for each title given. `--id NAME` sets the app id. Keeps the title of its active one in
the file $ACTIVE_LOG. Stops answering for good on SIGUSR1."""
import os, signal, sys, time
from PyQt6.QtCore import QTimer
from PyQt6.QtWidgets import QApplication, QLabel
titles = sys.argv[1:]; hang = []
app = QApplication(sys.argv[:1])
if titles[0] == '--id': app.setDesktopFileName(titles[1]); titles = titles[2:]
shown = [QLabel(t) for t in titles]
for w, t in zip(shown, titles): w.setWindowTitle(t); w.resize(400, 300); w.show()
signal.signal(signal.SIGUSR1, lambda *_: hang.append(1))
def tick():
    if hang: time.sleep(600)
    w = app.activeWindow(); open(os.environ['ACTIVE_LOG'], 'w').write(w.windowTitle() if w else '')
timer = QTimer(); timer.timeout.connect(tick); timer.start(200)
app.exec()
