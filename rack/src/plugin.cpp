#include "plugin.hpp"

rack::Plugin* pluginInstance;

void init(rack::Plugin* plugin) {
	pluginInstance = plugin;
	plugin->addModel(modelLeviathan);
}
