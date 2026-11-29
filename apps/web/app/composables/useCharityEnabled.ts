// 公益清單是否開啟（後端 CHARITY_LISTS_ENABLED 且 ORGS_ENABLED）；與 useOrgsEnabled 共用同一次 /public/status，取不到時視為關閉
export async function useCharityEnabled() {
  const { public: { apiBase } } = useRuntimeConfig()
  const { data } = await useAsyncData('pub-status', () =>
    fetchPublicStatus(apiBase).catch(() => null))
  return computed(() => data.value?.charity_lists_enabled === true)
}
