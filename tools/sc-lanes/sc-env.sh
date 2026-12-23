cd "$(dirname "${BASH_SOURCE[0]}")"
sc=$PWD/root/usr
export LD_LIBRARY_PATH="$sc/lib:$sc/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export QT_QPA_PLATFORM=offscreen QTWEBENGINEPROCESS_PATH="$sc/lib/x86_64-linux-gnu/qt5/libexec/QtWebEngineProcess"
export QTWEBENGINE_RESOURCES_PATH="$sc/share/qt5/resources" QTWEBENGINE_LOCALES_PATH="$sc/share/qt5/translations/qtwebengine_locales"
