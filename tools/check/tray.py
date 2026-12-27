"""Stands in for the system tray of a desktop: programs register their icons with it."""
from gi.repository import Gio, GLib
NAME = 'org.kde.StatusNotifierWatcher'
XML = f'''<node><interface name="{NAME}">
<method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
<property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
<property name="RegisteredStatusNotifierItems" type="as" access="read"/>
<signal name="StatusNotifierHostRegistered"/><signal name="StatusNotifierHostUnregistered"/>
</interface></node>'''
items = []
def call(bus, sender, path, interface, method, args, answer): items.append(args.unpack()[0]); answer.return_value(None)
def get(bus, sender, path, interface, name): return GLib.Variant('b', True) if name.startswith('Is') else GLib.Variant('as', items)
def ready(bus, name): bus.register_object('/StatusNotifierWatcher', Gio.DBusNodeInfo.new_for_xml(XML).interfaces[0], call, get, None)
Gio.bus_own_name(Gio.BusType.SESSION, NAME, Gio.BusNameOwnerFlags.NONE, ready, None, None)
GLib.MainLoop().run()
