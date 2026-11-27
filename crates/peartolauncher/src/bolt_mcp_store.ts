// The launcher uses Bolt's native MCP store and its existing server update action.
if (isBrowser && location.origin === 'http://127.0.0.1:5173') {
  Object.defineProperty(window, '__nexusSuiteConfigureMcp', {
    value: async (merge: (settings: MCPSettings) => MCPSettings | undefined): Promise<boolean> => {
      const state = useMCPStore.getState();

      if (!state.isInitialized || state.isUpdatingConfig) {
        return false;
      }

      const next = merge(state.settings);

      if (next) {
        await state.updateSettings(next);
      }

      return true;
    },
  });
}
