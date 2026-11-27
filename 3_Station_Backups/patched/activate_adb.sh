#!/bin/sh
# Persistent network ADB wrapper (original at activate_adb.root_original.sh)
case " $* " in
    *" deactivate "*)
        start-stop-daemon -S -b -x adbd
        exit 0
        ;;
esac
mkdir -p /data/quasar
touch /data/quasar/activate_adb_quasmodrom /data/quasar/activate_network_adb
start-stop-daemon -S -b -x adbd
exit 0
