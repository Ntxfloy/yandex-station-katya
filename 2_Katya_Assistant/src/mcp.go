package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"log"
	"net/http"
	"strings"
	"sync"
)

type MCPServerConfig struct {
	Name    string            `json:"name"`
	URL     string            `json:"url"`
	Headers map[string]string `json:"headers,omitempty"`
}

type MCPToolBinding struct {
	Server      MCPServerConfig
	OrigName    string
	ExposedName string
	Definition  map[string]any
}

type MCPManager struct {
	mu       sync.RWMutex
	client   *http.Client
	sessions map[string]string // server URL -> Mcp-Session-Id
	bindings map[string]MCPToolBinding
	defs     []map[string]any
}

func newMCPManager(client *http.Client, servers []MCPServerConfig) *MCPManager {
	m := &MCPManager{
		client:   client,
		sessions: map[string]string{},
		bindings: map[string]MCPToolBinding{},
	}
	if len(servers) > 0 {
		go m.discoverAll(servers)
	}
	return m
}

func (m *MCPManager) getSession(url string) string {
	m.mu.RLock()
	sid := m.sessions[url]
	m.mu.RUnlock()
	return sid
}

func (m *MCPManager) setSession(url, sid string) {
	if sid == "" {
		return
	}
	m.mu.Lock()
	m.sessions[url] = sid
	m.mu.Unlock()
}

func (m *MCPManager) initSession(srv MCPServerConfig) error {
	m.mu.Lock()
	delete(m.sessions, srv.URL)
	m.mu.Unlock()
	_, err := m.rpcCallRaw(srv, "initialize", map[string]any{
		"protocolVersion": "2024-11-05",
		"capabilities":    map[string]any{},
		"clientInfo":      map[string]any{"name": "katya-station", "version": "5.3"},
	}, false)
	if err != nil {
		return err
	}
	// Send Streamable HTTP notifications/initialized (best-effort, ignore 202/empty body)
	notif, _ := json.Marshal(map[string]any{
		"jsonrpc": "2.0",
		"method":  "notifications/initialized",
	})
	if req, rerr := http.NewRequest("POST", srv.URL, bytes.NewReader(notif)); rerr == nil {
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Accept", "application/json, text/event-stream")
		if sid := m.getSession(srv.URL); sid != "" {
			req.Header.Set("Mcp-Session-Id", sid)
		}
		for k, v := range srv.Headers {
			req.Header.Set(k, v)
		}
		if resp, derr := m.client.Do(req); derr == nil {
			_, _ = io.Copy(io.Discard, resp.Body)
			resp.Body.Close()
		}
	}
	return nil
}

func (m *MCPManager) rpcCallRaw(srv MCPServerConfig, method string, params any, useSession bool) (json.RawMessage, error) {
	payload := map[string]any{
		"jsonrpc": "2.0",
		"id":      1,
		"method":  method,
		"params":  params,
	}
	b, _ := json.Marshal(payload)
	req, err := http.NewRequest("POST", srv.URL, bytes.NewReader(b))
	if err != nil {
		return nil, err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Accept", "application/json, text/event-stream")
	if useSession {
		if sid := m.getSession(srv.URL); sid != "" {
			req.Header.Set("Mcp-Session-Id", sid)
		}
	}
	for k, v := range srv.Headers {
		req.Header.Set(k, v)
	}
	resp, err := m.client.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	if sid := resp.Header.Get("Mcp-Session-Id"); sid != "" {
		m.setSession(srv.URL, sid)
	}
	raw, _ := io.ReadAll(io.LimitReader(resp.Body, 512*1024))
	if resp.StatusCode != 200 {
		return nil, fmt.Errorf("MCP HTTP %d: %s", resp.StatusCode, strings.TrimSpace(string(raw)))
	}

	// Parse either plain JSON or Streamable HTTP SSE ("event: message\ndata: {...}")
	bodyStr := strings.TrimSpace(string(raw))
	if strings.HasPrefix(bodyStr, "event:") || strings.HasPrefix(bodyStr, "data:") {
		var lastData string
		for _, ln := range strings.Split(bodyStr, "\n") {
			ln = strings.TrimSpace(ln)
			if strings.HasPrefix(ln, "data:") {
				cand := strings.TrimSpace(strings.TrimPrefix(ln, "data:"))
				if cand != "" && cand != "[DONE]" {
					lastData = cand
				}
			}
		}
		if lastData != "" {
			bodyStr = lastData
		}
	}
	var rpcResp struct {
		Result json.RawMessage `json:"result"`
		Error  *struct {
			Code    int    `json:"code"`
			Message string `json:"message"`
		} `json:"error"`
	}
	if err := json.Unmarshal([]byte(bodyStr), &rpcResp); err != nil {
		return nil, fmt.Errorf("MCP JSON parse: %w (raw=%s)", err, bodyStr[:minInt(160, len(bodyStr))])
	}
	if rpcResp.Error != nil {
		return nil, fmt.Errorf("MCP error %d: %s", rpcResp.Error.Code, rpcResp.Error.Message)
	}
	return rpcResp.Result, nil
}

func minInt(a, b int) int {
	if a < b {
		return a
	}
	return b
}

func (m *MCPManager) rpcCall(srv MCPServerConfig, method string, params any) (json.RawMessage, error) {
	res, err := m.rpcCallRaw(srv, method, params, true)
	if err != nil && (strings.Contains(err.Error(), "HTTP 404") || strings.Contains(err.Error(), "HTTP 400") || strings.Contains(strings.ToLower(err.Error()), "session")) {
		// Re-establish Streamable HTTP session and retry once
		if ierr := m.initSession(srv); ierr == nil {
			return m.rpcCallRaw(srv, method, params, true)
		}
	}
	return res, err
}

func (m *MCPManager) discoverAll(servers []MCPServerConfig) {
	newBindings := map[string]MCPToolBinding{}
	var newDefs []map[string]any

	for _, srv := range servers {
		if srv.URL == "" {
			continue
		}
		if err := m.initSession(srv); err != nil {
			log.Printf("[MCP] %s initialize failed: %v", srv.Name, err)
			continue
		}
		res, err := m.rpcCall(srv, "tools/list", map[string]any{})
		if err != nil {
			log.Printf("[MCP] %s tools/list failed: %v", srv.Name, err)
			continue
		}
		var list struct {
			Tools []struct {
				Name        string         `json:"name"`
				Description string         `json:"description"`
				InputSchema map[string]any `json:"inputSchema"`
			} `json:"tools"`
		}
		if err := json.Unmarshal(res, &list); err != nil {
			log.Printf("[MCP] %s parse tools err: %v", srv.Name, err)
			continue
		}
		for _, t := range list.Tools {
			exposed := "mcp_" + srv.Name + "_" + t.Name
			if t.InputSchema == nil {
				t.InputSchema = map[string]any{"type": "object", "properties": map[string]any{}}
			}
			def := map[string]any{
				"type": "function",
				"function": map[string]any{
					"name":        exposed,
					"description": fmt.Sprintf("[MCP:%s] %s", srv.Name, t.Description),
					"parameters":  t.InputSchema,
				},
			}
			newBindings[exposed] = MCPToolBinding{
				Server:      srv,
				OrigName:    t.Name,
				ExposedName: exposed,
				Definition:  def,
			}
			newDefs = append(newDefs, def)
		}
		log.Printf("[MCP] %s loaded %d tools (session=%s)", srv.Name, len(list.Tools), m.getSession(srv.URL))
	}

	m.mu.Lock()
	m.bindings = newBindings
	m.defs = newDefs
	m.mu.Unlock()
}

func (m *MCPManager) HasSearchTool() bool {
	if m == nil {
		return false
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	for name := range m.bindings {
		low := strings.ToLower(name)
		if strings.Contains(low, "search") || strings.Contains(low, "searxng") {
			return true
		}
	}
	return false
}

func (m *MCPManager) ToolDefs() []map[string]any {
	if m == nil {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	out := make([]map[string]any, len(m.defs))
	copy(out, m.defs)
	return out
}

func (m *MCPManager) TryCall(name, argsJSON string) (string, bool) {
	if m == nil {
		return "", false
	}
	m.mu.RLock()
	b, ok := m.bindings[name]
	m.mu.RUnlock()
	if !ok {
		return "", false
	}
	var args map[string]any
	_ = json.Unmarshal([]byte(argsJSON), &args)
	if args == nil {
		args = map[string]any{}
	}
	res, err := m.rpcCall(b.Server, "tools/call", map[string]any{
		"name":      b.OrigName,
		"arguments": args,
	})
	if err != nil {
		return fmt.Sprintf("Ошибка MCP инструмента %s: %v", b.OrigName, err), true
	}
	var out struct {
		Content []struct {
			Type string `json:"type"`
			Text string `json:"text"`
		} `json:"content"`
	}
	if json.Unmarshal(res, &out) == nil && len(out.Content) > 0 {
		var parts []string
		for _, c := range out.Content {
			if c.Text != "" {
				parts = append(parts, c.Text)
			}
		}
		if len(parts) > 0 {
			joined := strings.Join(parts, "\n")
			if len([]rune(joined)) > 4000 {
				joined = string([]rune(joined)[:4000])
			}
			return joined, true
		}
	}
	return string(res), true
}
