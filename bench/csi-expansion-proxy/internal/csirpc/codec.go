// Package csirpc shares the wire codec of the two test proxies.
package csirpc

// RawProto forwards unary CSI protobuf messages unchanged.
type RawProto struct{}

func (RawProto) Name() string                      { return "proto" }
func (RawProto) Marshal(value any) ([]byte, error) { return *value.(*[]byte), nil }
func (RawProto) Unmarshal(data []byte, value any) error {
	*value.(*[]byte) = append([]byte(nil), data...)
	return nil
}
