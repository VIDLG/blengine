/// In-process registry of machine-addressable harness nodes (controls and status projections).
class HarnessNode {
  const HarnessNode({
    this.text,
    this.disabled,
    this.press,
    this.setText,
  });

  final String Function()? text;
  final bool Function()? disabled;
  final void Function()? press;
  final void Function(String value)? setText;
}

class SceneHarnessRegistry {
  final Map<String, HarnessNode> _nodes = <String, HarnessNode>{};
  Future<void> Function()? _resetHandler;

  void registerNode(String id, HarnessNode node) {
    _nodes[id] = node;
  }

  void unregisterNode(String id) {
    _nodes.remove(id);
  }

  HarnessNode? getNode(String id) => _nodes[id];

  void setResetHandler(Future<void> Function()? handler) {
    _resetHandler = handler;
  }

  Future<void> resetSurface() async {
    final handler = _resetHandler;
    if (handler != null) {
      await handler();
    }
  }

  void clear() {
    _nodes.clear();
    _resetHandler = null;
  }
}
