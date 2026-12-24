import './style.css';

const KEY = 'shopping-list';
const items = JSON.parse(localStorage.getItem(KEY) || '[]');
const list = document.getElementById('list');

function save() {
  localStorage.setItem(KEY, JSON.stringify(items));
}

function render() {
  list.replaceChildren(
    ...items.map((text, i) => {
      const li = document.createElement('li');
      li.textContent = text;
      const remove = document.createElement('button');
      remove.textContent = '×';
      remove.title = 'Remove';
      remove.addEventListener('click', () => {
        items.splice(i, 1);
        save();
        render();
      });
      li.append(remove);
      return li;
    }),
  );
}

document.getElementById('add').addEventListener('submit', (event) => {
  event.preventDefault();
  const input = document.getElementById('item');
  const text = input.value.trim();
  if (!text) return;
  items.push(text);
  input.value = '';
  save();
  render();
});

render();
