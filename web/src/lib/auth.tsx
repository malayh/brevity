import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  fetchMeApi,
  getStoredToken,
  loginApi,
  setStoredToken,
  setUnauthorizedHandler,
  type MeResponse,
} from "./api";

interface AuthCtx {
  token: string | null;
  me: MeResponse | null;
  isLoading: boolean;
  expiredNotice: boolean;
  login: (email: string, password: string) => Promise<void>;
  logout: () => void;
  clearExpiredNotice: () => void;
}

const Ctx = createContext<AuthCtx>({
  token: null,
  me: null,
  isLoading: false,
  expiredNotice: false,
  login: async () => {},
  logout: () => {},
  clearExpiredNotice: () => {},
});

export function AuthProvider({ children }: { children: ReactNode }) {
  const queryClient = useQueryClient();
  const [token, setToken] = useState<string | null>(() => getStoredToken());
  const [expiredNotice, setExpiredNotice] = useState(false);

  const logout = useCallback(() => {
    setStoredToken(null);
    setToken(null);
    queryClient.clear();
  }, [queryClient]);

  useEffect(() => {
    setUnauthorizedHandler(() => {
      setExpiredNotice(true);
      logout();
    });
  }, [logout]);

  const meQuery = useQuery({
    queryKey: ["auth", "me", token],
    queryFn: fetchMeApi,
    enabled: Boolean(token),
    retry: false,
  });

  const login = useCallback(
    async (email: string, password: string) => {
      const res = await loginApi(email, password);
      setExpiredNotice(false);
      setStoredToken(res.token);
      setToken(res.token);
      await queryClient.invalidateQueries({ queryKey: ["auth", "me"] });
    },
    [queryClient],
  );

  return (
    <Ctx.Provider
      value={{
        token,
        me: meQuery.data ?? null,
        isLoading: Boolean(token) && meQuery.isLoading,
        expiredNotice,
        login,
        logout,
        clearExpiredNotice: () => setExpiredNotice(false),
      }}
    >
      {children}
    </Ctx.Provider>
  );
}

export function useAuth() {
  return useContext(Ctx);
}
