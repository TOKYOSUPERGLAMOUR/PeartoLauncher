      const handleNexusModels = () => {
        const saved = JSON.parse(localStorage.getItem('provider_settings') || '{}');
        const current = nexusProvidersStore.get();

        if (saved.OpenAILike) {
          nexusProvidersStore.setKey('OpenAILike', {
            ...current.OpenAILike,
            ...saved.OpenAILike,
            name: 'OpenAILike',
          });
        } else if (current.OpenAILike) {
          nexusProvidersStore.setKey('OpenAILike', {
            ...current.OpenAILike,
            settings: { enabled: false },
          });
        }

        const nextProvider = PROVIDER_LIST.find((item) => item.name === Cookies.get('selectedProvider'));
        setProvider((nextProvider || DEFAULT_PROVIDER) as ProviderInfo);
        setModel(Cookies.get('selectedModel') || DEFAULT_MODEL);
        const apiKeys: Record<string, string> = JSON.parse(Cookies.get('apiKeys') || '{}');
        window.dispatchEvent(new CustomEvent<ApiKeysUpdatedDetail>(API_KEYS_UPDATED_EVENT, {
          detail: { apiKeys, providerName: 'OpenAILike' },
        }));
      };

      window.addEventListener(API_KEYS_UPDATED_EVENT, handleApiKeysUpdated);
      window.addEventListener('nexus-suite:models-changed', handleNexusModels);

      return () => {
        window.removeEventListener(API_KEYS_UPDATED_EVENT, handleApiKeysUpdated);
        window.removeEventListener('nexus-suite:models-changed', handleNexusModels);
      };
